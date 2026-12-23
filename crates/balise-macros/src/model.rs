//! `#[derive(Model)]`: a struct stored in a table. It writes the alias of its id (`OrderId`),
//! implements `Model`, and registers each field with its column and shape for the schema.
//!
//! What can be checked from the declaration alone is checked here, with the span of the
//! mistake: the id, the timestamps, integers too large for a database, and who owns the rows.

use std::collections::HashSet;

use balise_core::error_codes::{CMP0029, CMP0046};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{DeriveInput, Expr, GenericArgument, Ident, LitStr, PathArguments, Type};

use crate::enums::snake_case;
use crate::error;
use crate::input::{FieldRules, is_float, named_fields};

/// Who owns the rows, as declared.
enum Owner {
    None,
    Public,
    By(Ident),
    Through(Ident),
}

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(invalid(
            input.generics.span(),
            "it cannot have generics or lifetimes",
        ));
    }
    let fields = named_fields(&input, "Model").map_err(|_| {
        invalid(
            name.span(),
            "it derives on a struct with named fields, one per column",
        )
    })?;

    let snake = snake_case(&name.to_string());
    let mut table = plural(&snake);
    let mut prefix = snake.clone();
    let mut owner = Owner::None;
    // `#[model(public, owned_by = User)]`: everyone reads the rows, only their owner writes.
    let mut everyone_reads = false;
    let mut expected_rows: Option<u64> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("model")) {
        attr.parse_nested_meta(|meta| {
            let declared = |owner: &Owner| !matches!(owner, Owner::None);
            if meta.path.is_ident("table") {
                table = meta.value()?.parse::<LitStr>()?.value();
            } else if meta.path.is_ident("prefix") {
                let lit = meta.value()?.parse::<LitStr>()?;
                if !valid_prefix(&lit.value()) {
                    return Err(invalid(
                        lit.span(),
                        "a prefix is lowercase letters and `_`, starting and ending with a letter",
                    ));
                }
                prefix = lit.value();
            } else if meta.path.is_ident("owned_by") || meta.path.is_ident("owned_through") {
                // `public, owned_by = User`: rows everyone reads, which their owner writes.
                if declared(&owner) && !matches!(owner, Owner::Public) {
                    return Err(invalid(meta.path.span(), "who owns the rows is said once"));
                }
                if matches!(owner, Owner::Public) {
                    everyone_reads = true;
                }
                let ident: Ident = meta.value()?.parse()?;
                owner = match meta.path.is_ident("owned_by") {
                    true => Owner::By(ident),
                    false => Owner::Through(ident),
                };
            } else if meta.path.is_ident("public") {
                match &owner {
                    Owner::By(_) | Owner::Through(_) if !everyone_reads => everyone_reads = true,
                    Owner::None => owner = Owner::Public,
                    _ => {
                        return Err(invalid(meta.path.span(), "who owns the rows is said once"));
                    }
                }
            } else if meta.path.is_ident("expected_rows") {
                let lit = meta.value()?.parse::<LitStr>()?;
                expected_rows = Some(rows(&lit.value()).ok_or_else(|| {
                    invalid(
                        lit.span(),
                        "`expected_rows` is a number of rows, with `k`, `M` or `G` for thousands, millions or billions: `\"500\"`, `\"250k\"`, `\"1.5M\"`",
                    )
                })?);
            } else {
                return Err(invalid(
                    meta.path.span(),
                    &format!("unknown attribute; expected {MODEL_ATTRIBUTES}"),
                ));
            }
            Ok(())
        })?;
    }

    // The id comes first, typed with the alias this derive writes.
    let id_alias = format_ident!("{}Id", name);
    match fields.first() {
        Some(field)
            if field.ident.as_ref().is_some_and(|i| i == "id")
                && (last_ident(&field.ty).is_some_and(|i| *i == id_alias)
                    || generic_of(&field.ty, "Id")
                        .is_some_and(|t| last_ident(t) == Some(name))) => {}
        Some(field) => {
            return Err(invalid(
                field.span(),
                &format!("its first field is its id: `pub id: {id_alias},`"),
            ));
        }
        None => {
            return Err(invalid(
                name.span(),
                &format!("it needs an id: `pub id: {id_alias},`"),
            ));
        }
    }

    let private = quote!(::balise::__private);
    let mut infos = Vec::new();
    let mut model_rules = Vec::new();
    // The fields of a unique key, which inputs linked to the model number in their fakes.
    let mut unique_names: Vec<String> = Vec::new();
    let mut rule_checks = Vec::new();
    let mut defaults = Vec::new();
    let mut checks: Vec<(LitStr, String)> = Vec::new();
    let mut casts = Vec::new();
    let mut indexes = Vec::new();
    let mut columns_fields = Vec::new();
    let mut columns_values = Vec::new();
    let mut key_columns_fields = Vec::new();
    let mut key_columns_values = Vec::new();
    let mut column_names = Vec::new();
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    let mut new_fields = Vec::new();
    let mut new_values = Vec::new();
    let mut updated_at = quote!(::core::option::Option::None);
    let mut stamped = None;
    let mut user_field = None;
    // The field of the owner, `user: BelongsTo<User>` with `owned_by = User`: a new row takes
    // an `Owner`, from the current user, never an id an input carried.
    let owner_field: Option<(Ident, Ident)> = match &owner {
        Owner::By(user) => fields
            .iter()
            .find(|f| generic_of(&f.ty, "BelongsTo").and_then(last_ident) == Some(user))
            .and_then(|f| Some((f.ident.clone()?, user.clone()))),
        _ => None,
    };
    // Each field with a column, and its column: what `#[unique]` and `owned_by` name.
    let mut field_columns: Vec<(String, String)> = Vec::new();
    // The columns of each key that holds for every row, `#[field(unique)]` included.
    let mut full_unique: Vec<Vec<String>> = Vec::new();
    // The same full unique keys with their column indices, for `Key<M>` impls.
    let mut full_unique_keys: Vec<(Vec<usize>, Vec<String>)> = Vec::new();
    // Their types, which the conditions of a partial key are checked against.
    let mut field_types: Vec<(String, Type)> = Vec::new();
    // `shop: BelongsTo<Shop>` and `coupon: Option<BelongsTo<Coupon>>`: the field, its
    // target, and whether it is optional.
    let mut belongs: Vec<(Ident, Type, bool)> = Vec::new();
    // `orders: HasMany<Order>`, with the field of `Order` it goes through, when named.
    let mut has_many: Vec<(Ident, Type, Option<Ident>)> = Vec::new();
    // The value of each field in a row of fake values.
    let mut fake_values = Vec::new();
    let model_name = name.to_string();
    // The fields of a unique key: their fake values are numbered.
    let mut unique_fields: Vec<String> = Vec::new();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("unique")) {
        if let Ok(key) = attr.parse_args::<KeyAttribute>() {
            unique_fields.extend(key.fields.iter().map(|n| n.unraw().to_string()));
        }
    }
    for field in fields.iter() {
        let ident = field.ident.as_ref().expect("named fields");
        let field_name = ident.unraw().to_string();
        let ty = &field.ty;
        let relation_attr = field.attrs.iter().find(|a| a.path().is_ident("relation"));
        // The other side of a `BelongsTo`: no column.
        if let Some(child) = generic_of(ty, "HasMany") {
            if let Some(attr) = field.attrs.iter().find(|a| a.path().is_ident("field")) {
                return Err(invalid(
                    attr.span(),
                    "a `HasMany` has no column: `#[field(…)]` does not apply to it",
                ));
            }
            let mut by = None;
            if let Some(attr) = relation_attr {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("by") {
                        by = Some(meta.value()?.parse::<Ident>()?);
                        Ok(())
                    } else {
                        Err(invalid(
                            meta.path.span(),
                            &format!(
                                "unknown attribute; expected {RELATION_ATTRIBUTES}, the field of the other model that refers to this one"
                            ),
                        ))
                    }
                })?;
            }
            reads.push(quote! { #ident: #private::orm::HasMany::unloaded() });
            new_values.push(quote! { #ident: #private::orm::HasMany::unloaded() });
            fake_values.push(quote! { #ident: #private::orm::HasMany::unloaded() });
            has_many.push((ident.clone(), child.clone(), by));
            continue;
        }
        if generic_of(ty, "Option").is_some_and(|inner| generic_of(inner, "HasMany").is_some()) {
            return Err(invalid(
                ty.span(),
                "a `HasMany` is never optional: none is an empty list, `HasMany<…>`",
            ));
        }
        if let Some(attr) = relation_attr {
            return Err(invalid(
                attr.span(),
                "`#[relation(…)]` goes on a field of type `HasMany<…>`",
            ));
        }
        let index = column_names.len();
        if matches!(field_name.as_str(), "created_at" | "updated_at")
            && last_ident(ty).is_none_or(|i| i != "DateTime")
        {
            return Err(invalid(
                ty.span(),
                &format!("`{field_name}` is a `DateTime`, which Balise fills in"),
            ));
        }
        if let Some(large) = too_large(ty) {
            return Err(invalid(
                ty.span(),
                &format!(
                    "`{large}` does not fit in a database integer, which is at most an `i64`: use `i64`"
                ),
            ));
        }
        // `Option<BelongsTo<T>>` refers to a row of `T` too, stored in `{field}_id`.
        let target_type = generic_of(generic_of(ty, "Option").unwrap_or(ty), "BelongsTo");
        let target = target_type.and_then(last_ident);
        if target.is_some_and(|t| t == "User") {
            user_field = Some(ident.clone());
        }
        if let Some(target_type) = target_type {
            belongs.push((
                ident.clone(),
                target_type.clone(),
                generic_of(ty, "Option").is_some(),
            ));
        }
        let mut column = match target {
            Some(_) => format!("{field_name}_id"),
            None => field_name.clone(),
        };
        let declared = FieldDeclaration::parse(field)?;
        if let Some(column_name) = &declared.column {
            column = column_name.value();
        }
        let managed = matches!(field_name.as_str(), "id" | "created_at" | "updated_at");
        if let Some(default) = declared.default.as_ref().filter(|_| managed) {
            return Err(invalid(
                default.span(),
                &format!("Balise fills in `{field_name}`: it has no default"),
            ));
        }
        if let Some(fake) = &declared.fake {
            let reason = if managed {
                Some(format!("Balise fills in `{field_name}`"))
            } else if target_type.is_some() {
                Some(
                    "a reference gets the parent the factory creates, or the one a test sets"
                        .to_string(),
                )
            } else if declared.default.is_some() {
                Some("a field with a default keeps it in a factory".to_string())
            } else if declared.unique.is_some() || unique_fields.contains(&field_name) {
                Some(
                    "the fake values of a unique key are numbered, so that rows never collide"
                        .to_string(),
                )
            } else {
                None
            };
            if let Some(reason) = reason {
                return Err(invalid(
                    fake.span(),
                    &format!("`{field_name}` has no `fake`: {reason}"),
                ));
            }
        }
        // A `fake` written as a text is compared with the field's `refuse` rules here; another
        // expression is checked when the factory makes a row.
        if let Some(Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(text),
            ..
        })) = &declared.fake
            && declared
                .rules
                .refuse
                .iter()
                .any(|r| r.matches(&text.value()))
        {
            return Err(error(
                text.span(),
                CMP0046,
                &[
                    ("field", field_name.as_str()),
                    ("reason", "its `fake` is refused by a `refuse` rule"),
                ],
                &[],
            ));
        }
        if let Some(on_delete) = &declared.on_delete {
            let reference = generic_of(generic_of(ty, "Option").unwrap_or(ty), "BelongsTo");
            if reference.is_none() {
                return Err(invalid(
                    on_delete.span(),
                    "`on_delete` goes on a field of type `BelongsTo<…>`",
                ));
            }
            if on_delete == "set_null" && generic_of(ty, "Option").is_none() {
                return Err(invalid(
                    on_delete.span(),
                    "`on_delete = set_null` empties the field: its type is `Option<BelongsTo<…>>`",
                ));
            }
        }
        if let Some(constraint) = &declared.constraint
            && declared.check.is_none()
            && !declared.rules.any()
        {
            return Err(invalid(
                constraint.span(),
                "`constraint` names the `CHECK` of the column: declare `check = \"…\"`, `min`, `max` or `length` with it",
            ));
        }
        if let Some(check) = &declared.check {
            checks.push((check.clone(), name.to_string()));
        }
        if declared.unique.is_some() || unique_fields.contains(&field_name) {
            unique_names.push(field_name.clone());
        }
        if declared.unique.is_some() {
            full_unique.push(vec![column.clone()]);
            full_unique_keys.push((vec![index], vec![column.clone()]));
            indexes.push(
                quote!(#private::orm::IndexInfo { columns: &[#column], unique: true, when: &[] }),
            );
        }
        // The rules of the password, of which `password_hash` is the hash: no column holds it,
        // so no `CHECK`; inputs linked to the model give them to their field `password`, and
        // the commands of accounts read them.
        if declared.password.any() {
            let data = declared.password.data(&private);
            model_rules.push(quote!(#private::FieldRules { field: "password", rules: #data }));
        }
        // The rules are data, which inputs linked to the model read; their types are checked
        // here, on the field.
        let rules_data = declared.rules.data(&private);
        if declared.rules.any() {
            model_rules
                .push(quote!(#private::FieldRules { field: #field_name, rules: #rules_data }));
            let calls = declared.rules.checks(&private);
            rule_checks.push(quote! {
                if let ::core::option::Option::Some(__balise_value) =
                    #private::InputField::inner(&__balise_row.#ident)
                {
                    #(let _ = #calls;)*
                }
            });
        }
        let default = match &declared.default {
            Some(expr) => quote_spanned! {expr.span()=>
                ::core::option::Option::Some(|| {
                    let __balise_value: #ty = #expr;
                    <#ty as #private::Shaped>::store(&__balise_value)
                })
            },
            None => quote!(::core::option::Option::None),
        };
        let on_delete = match declared.on_delete.as_ref().map(|i| i.to_string()) {
            Some(rule) => {
                let sql = rule.replace('_', " ");
                quote!(::core::option::Option::Some(#sql))
            }
            None => quote!(::core::option::Option::None),
        };
        let some_text = |text: &Option<LitStr>| match text {
            Some(text) => quote!(::core::option::Option::Some(#text)),
            None => quote!(::core::option::Option::None),
        };
        let (check, constraint) = (some_text(&declared.check), some_text(&declared.constraint));
        let sql_type = some_text(&declared.sql_type);
        if let Some(sql_type) = &declared.sql_type {
            casts.push(quote!((#column, #sql_type)));
        }
        infos.push(quote_spanned! {ty.span()=>
            #private::orm::FieldInfo {
                name: #field_name,
                column: #column,
                shape: <#ty as #private::Shaped>::shape(),
                rules: #rules_data,
                default: #default,
                on_delete: #on_delete,
                check: #check,
                constraint: #constraint,
                sql_type: #sql_type,
            }
        });
        // What a query compares the column with: the id for a `BelongsTo`, the value inside
        // an `Option`.
        let optional = generic_of(ty, "Option");
        let inner = optional.unwrap_or(ty);
        let nullable = optional.is_some();
        let compared = match generic_of(inner, "BelongsTo") {
            Some(target) => quote!(#private::orm::Id<#target>),
            None => quote!(#inner),
        };
        columns_fields.push(quote! { pub #ident: #private::orm::Column<#name, #compared> });
        columns_values
            .push(quote! { #ident: #private::orm::Column::new(#column, #index, #nullable) });
        key_columns_fields.push(quote! { pub #ident: #private::orm::KeyColumn<#name, #index> });
        key_columns_values.push(quote! { #ident: #private::orm::KeyColumn::new() });
        column_names.push(column.clone());
        field_columns.push((field_name.clone(), column.clone()));
        field_types.push((field_name.clone(), ty.clone()));
        // At the field's type: a type Balise cannot store is reported once, there.
        reads.push(quote_spanned! {ty.span()=>
            #ident: #private::orm::field(&mut values, #field_name, <#ty as #private::Shaped>::load)?
        });
        writes.push(quote_spanned! {ty.span()=> <#ty as #private::Shaped>::store(&self.#ident) });
        let fake = match (field_name.as_str(), target_type, &declared.default) {
            // The model says what the factory gives, for a rule the fields cannot meet alone.
            _ if declared.fake.is_some() => {
                let expr = declared.fake.as_ref().expect("checked");
                let refused = (!declared.rules.refuse.is_empty()).then(|| {
                    quote! {
                        #private::fake::unrefused(#model_name, #field_name, #rules_data, &__balise_value);
                    }
                });
                quote_spanned! {expr.span()=> {
                    let __balise_value: #ty = #expr;
                    #refused
                    __balise_value
                }}
            }
            ("id", ..) => quote!(#private::orm::Id::new()),
            ("created_at" | "updated_at", ..) => quote!(#private::DateTime::now()),
            // A parent is created when the row is written, unless the test gives one.
            (_, Some(_), _) if generic_of(ty, "Option").is_some() => {
                quote!(::core::option::Option::None)
            }
            (_, Some(_), _) => quote!(#private::orm::BelongsTo::unset()),
            (_, None, Some(expr)) => quote_spanned! {expr.span()=> {
                let __balise_value: #ty = #expr;
                __balise_value
            }},
            (_, None, None) => {
                let unique = declared.unique.is_some() || unique_fields.contains(&field_name);
                quote_spanned! {ty.span()=>
                    (&#private::fake::Field::<#ty>::new()).make(faker, &#private::fake::Hint {
                        owner: #model_name,
                        field: #field_name,
                        rules: #rules_data,
                        inherited: &[],
                        one_of: &[],
                        unique: #unique,
                        sql_type: #sql_type,
                    })
                }
            }
        };
        fake_values.push(quote! { #ident: #fake });
        // The id and the timestamps are Balise's: a new row has the others.
        match field_name.as_str() {
            "id" => new_values.push(quote! { #ident: #private::orm::Id::new() }),
            "created_at" | "updated_at" => {
                if field_name == "updated_at" {
                    updated_at = quote!(::core::option::Option::Some(#index));
                    stamped = Some(quote!(impl #private::orm::Stamped for #name {}));
                }
                new_values.push(quote! { #ident: __balise_now })
            }
            // A field with a default is set by `with_<field>`.
            _ => match &declared.default {
                Some(expr) => {
                    new_values.push(quote! { #ident: #expr });
                    let with = format_ident!("with_{}", ident.unraw());
                    defaults.push((ident.clone(), ty.clone(), with));
                }
                None => {
                    let docs = field.attrs.iter().filter(|a| a.path().is_ident("doc"));
                    match &owner_field {
                        Some((owner, user)) if owner == ident => {
                            new_fields.push(quote! {
                                #(#docs)*
                                /// Its owner: `user.owner()`, from the handler's `CurrentUser`.
                                pub #ident: #private::orm::Owner<#user>
                            });
                            new_values.push(quote! { #ident: self.#ident.id().into() });
                        }
                        _ => {
                            new_fields.push(quote! { #(#docs)* pub #ident: #ty });
                            new_values.push(quote! { #ident: self.#ident });
                        }
                    }
                }
            },
        }
    }

    // `#[unique(shop, reference)]` and `#[index(shop, created_at)]`, by field name, then the
    // rows they hold for: `when(is_cover = true)`.
    let mut condition_checks = Vec::new();
    // Each key, to refuse a key declared twice or a partial one that a full key makes useless.
    let mut seen_keys: Vec<SeenKey> = Vec::new();
    for attr in &input.attrs {
        let unique = attr.path().is_ident("unique");
        if !unique && !attr.path().is_ident("index") {
            continue;
        }
        let key: KeyAttribute = attr.parse_args()?;
        if key.fields.is_empty() {
            return Err(invalid(
                attr.span(),
                "it names the fields of the key: `#[unique(shop, reference)]`",
            ));
        }
        let mut columns = Vec::new();
        let mut key_indices = Vec::new();
        for field in &key.fields {
            match field_column_of(&field_columns, field) {
                Some((idx, column)) => {
                    key_indices.push(idx);
                    columns.push(column);
                }
                None => {
                    return Err(invalid(
                        field.span(),
                        &format!("`{name}` has no field `{field}`"),
                    ));
                }
            }
        }
        let mut when = Vec::new();
        for condition in &key.when {
            let Some(column) = column_names_of(&field_columns, &condition.field) else {
                return Err(invalid(
                    condition.field.span(),
                    &format!("`{name}` has no field `{}`", condition.field),
                ));
            };
            let field_name = condition.field.unraw().to_string();
            let ty = field_types
                .iter()
                .find(|(field, _)| *field == field_name)
                .map(|(_, ty)| ty)
                .expect("a field with a column has its type");
            let optional = generic_of(ty, "Option").is_some();
            let not = condition.not;
            // The value is written against the field's type: a wrong type or variant is
            // the compiler's error, on the value.
            let wrap = |value: TokenStream| match optional {
                true => quote!(::core::option::Option::Some(#value)),
                false => value,
            };
            let (value, typed) = match &condition.value {
                ConditionValue::Bool(lit) => {
                    let value = lit.value;
                    (
                        quote!(#private::orm::KeyValue::Bool(#value)),
                        Some(wrap(quote!(#lit))),
                    )
                }
                ConditionValue::Null(span) => {
                    if !optional {
                        return Err(invalid(
                            *span,
                            &format!(
                                "`{field_name}` is not optional, it is never empty: `None` applies to an `Option` field"
                            ),
                        ));
                    }
                    (quote!(#private::orm::KeyValue::Null), None)
                }
                ConditionValue::Variant(path) => {
                    let mut owner = path.clone();
                    owner.segments.pop();
                    owner.segments.pop_punct();
                    (
                        quote_spanned! {path.span()=>
                            #private::orm::KeyValue::Text(
                                <#owner as #private::Enum>::VALUES[#path as usize]
                            )
                        },
                        Some(wrap(quote!(#path))),
                    )
                }
            };
            if let Some(typed) = typed {
                condition_checks.push(quote_spanned! {condition.field.span()=>
                    let _: #ty = #typed;
                });
            }
            when.push(
                quote!(#private::orm::KeyCondition { column: #column, not: #not, value: #value }),
            );
        }
        if key.has_when && when.is_empty() {
            return Err(invalid(
                attr.span(),
                "`when()` names a condition: `when(is_cover = true)`",
            ));
        }
        let when_text = key.when_text();
        if !when.is_empty()
            && seen_keys
                .iter()
                .any(|seen| seen.columns == columns && seen.when == when_text)
        {
            return Err(invalid(
                attr.span(),
                "another key has the same fields and the same condition",
            ));
        }
        if unique && key.when.is_empty() {
            full_unique.push(columns.clone());
            full_unique_keys.push((key_indices, columns.clone()));
        }
        seen_keys.push(SeenKey {
            unique,
            columns: columns.clone(),
            when: when_text,
            span: attr.span(),
        });
        indexes.push(quote!(#private::orm::IndexInfo { columns: &[#(#columns),*], unique: #unique, when: &[#(#when),*] }));
    }

    for seen in &seen_keys {
        if seen.unique && !seen.when.is_empty() && full_unique.contains(&seen.columns) {
            return Err(invalid(
                seen.span,
                "a unique key on these fields without a condition exists: a partial key on them would be redundant",
            ));
        }
    }

    // A `check` names columns of the table: one it does not have is a mistake of the model.
    for (check, _) in &checks {
        if let Some(unknown) = unknown_column(&check.value(), &column_names) {
            return Err(invalid(
                check.span(),
                &format!(
                    "`{unknown}` is not a column of `{name}`; its columns are {}",
                    column_names
                        .iter()
                        .map(|c| format!("`{c}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
    }

    let field_type = |field: &Ident| {
        fields
            .iter()
            .find(|f| f.ident.as_ref().is_some_and(|i| i.unraw() == *field))
            .map(|f| &f.ty)
    };
    let (ownership, owner_checks) = match &owner {
        Owner::None if user_field.is_some() => {
            let field = user_field.expect("checked");
            return Err(invalid(
                field.span(),
                &format!(
                    "`{field}` refers to a `User`: say who owns the rows, with `#[model(owned_by = User)]` or `#[model(public)]`"
                ),
            ));
        }
        Owner::None | Owner::Public => (quote!(#private::orm::Ownership::Public), quote!()),
        Owner::By(user) => {
            let field = fields
                .iter()
                .find(|f| generic_of(&f.ty, "BelongsTo").and_then(last_ident) == Some(user));
            let Some(field) = field else {
                return Err(invalid(
                    user.span(),
                    &format!(
                        "`owned_by = {user}` needs a field `{}: BelongsTo<{user}>`; a model owned through another one says `owned_through = <field>`",
                        snake_case(&user.to_string())
                    ),
                ));
            };
            let owner_name = user.to_string();
            let field_name = field
                .ident
                .as_ref()
                .expect("named fields")
                .unraw()
                .to_string();
            (
                quote!(#private::orm::Ownership::OwnedBy { owner: #owner_name, field: #field_name }),
                quote!(),
            )
        }
        Owner::Through(field) => {
            let Some(parent) = field_type(field).and_then(|ty| generic_of(ty, "BelongsTo")) else {
                return Err(invalid(
                    field.span(),
                    &format!(
                        "`owned_through = {field}` names a field of type `BelongsTo<…>` of this model"
                    ),
                ));
            };
            let field_name = field.unraw().to_string();
            (
                quote!(#private::orm::Ownership::OwnedThrough { field: #field_name }),
                // The model it goes through is itself owned.
                quote_spanned!(field.span()=> const _: fn() = #private::orm::owned::<#parent>;),
            )
        }
    };
    let column_of = |field: &Ident| column_names_of(&field_columns, field);
    let owned = match &owner {
        Owner::By(user) => {
            let field = fields
                .iter()
                .find(|f| generic_of(&f.ty, "BelongsTo").and_then(last_ident) == Some(user))
                .and_then(|f| f.ident.clone())
                .expect("checked above");
            let column = column_of(&field).expect("a field of the model");
            quote! {
                impl #private::orm::HasOwners for #name {}
                impl #private::orm::Owned for #name {
                    type Owner = #user;
                    fn owner_filter(owner: #private::Stored) -> #private::orm::Condition {
                        #private::orm::Condition::owner(#column, owner)
                    }
                }
            }
        }
        Owner::Through(field) => {
            let parent = field_type(field)
                .and_then(|ty| generic_of(ty, "BelongsTo"))
                .expect("checked above");
            let column = column_of(field).expect("a field of the model");
            quote! {
                impl #private::orm::HasOwners for #name {}
                impl #private::orm::Owned for #name {
                    type Owner = <#parent as #private::orm::Owned>::Owner;
                    fn owner_filter(owner: #private::Stored) -> #private::orm::Condition {
                        #private::orm::Condition::through::<#parent>(
                            #column,
                            <#parent as #private::orm::Owned>::owner_filter(owner),
                        )
                    }
                }
            }
        }
        _ => quote!(),
    };
    // A public model reads its rows directly; an owned one says whose first.
    let (public, relation_scope) = match &owner {
        Owner::By(_) | Owner::Through(_) if !everyone_reads => {
            (quote!(), quote!(#private::orm::Unscoped))
        }
        Owner::By(_) | Owner::Through(_) => (
            quote!(impl #private::orm::Public for #name {}),
            quote!(#private::orm::Free),
        ),
        _ => (
            quote!(impl #private::orm::Public for #name {}),
            quote!(#private::orm::Free),
        ),
    };
    let through = match &owner {
        Owner::Through(field) => Some(field.unraw().to_string()),
        _ => None,
    };

    // Compile-time `Key<M>` impls for `upsert`: each full unique key (with the owner field
    // included on an owned model), in its declared order and permutations (and without the
    // owner field when owned, so `|o| o.reference` works alongside `|o| (o.user, o.reference)`).
    let owner_index: Option<usize> = match &owner {
        Owner::By(_) => owner_field
            .as_ref()
            .and_then(|(field, _)| field_column_of(&field_columns, field).map(|(idx, _)| idx)),
        Owner::Through(field) => field_column_of(&field_columns, field).map(|(idx, _)| idx),
        Owner::None | Owner::Public => None,
    };
    let mut key_impls = Vec::new();
    let mut emitted_keys: HashSet<Vec<usize>> = HashSet::new();
    let mut emit_key_impls = |seq: &[usize], cols: &[String]| {
        for perm in key_permutations(seq) {
            if !emitted_keys.insert(perm.clone()) {
                continue;
            }
            let target = match perm.as_slice() {
                [i] => quote!(#private::orm::KeyColumn<#name, #i>),
                many => quote!((#(#private::orm::KeyColumn<#name, #many>),*)),
            };
            key_impls.push(quote! {
                impl #private::orm::Key<#name> for #target {
                    const COLUMNS: &'static [&'static str] = &[#(#cols),*];
                }
            });
        }
    };
    for (indices, cols) in full_unique_keys {
        let mut dedup_indices = Vec::with_capacity(indices.len());
        let mut dedup_cols = Vec::with_capacity(cols.len());
        for (idx, col) in indices.into_iter().zip(cols) {
            if !dedup_indices.contains(&idx) {
                dedup_indices.push(idx);
                dedup_cols.push(col);
            }
        }
        if let Some(owner_idx) = owner_index {
            if !dedup_indices.contains(&owner_idx) {
                continue;
            }
            emit_key_impls(&dedup_indices, &dedup_cols);
            let without_owner: Vec<usize> = dedup_indices
                .iter()
                .copied()
                .filter(|&i| i != owner_idx)
                .collect();
            if !without_owner.is_empty() {
                emit_key_impls(&without_owner, &dedup_cols);
            }
        } else {
            emit_key_impls(&dedup_indices, &dedup_cols);
        }
    }

    // Relations: each `BelongsTo` field, and each `HasMany`.
    let relations_struct = format_ident!("{}Relations", name);
    let mut relation_fields = Vec::new();
    let mut relation_values = Vec::new();
    let mut parents = Vec::new();
    for (ident, target, optional) in &belongs {
        // The row a model is owned through has its owner: loading it needs no scope.
        let scope = match through.as_deref() == Some(ident.unraw().to_string().as_str()) {
            true => quote!(#private::orm::Free),
            false => quote!(<#target as #private::orm::Model>::RelationScope),
        };
        relation_fields.push(quote_spanned! {target.span()=>
            pub #ident: #private::orm::ToOne<#name, #target, #scope>
        });
        let slot = match optional {
            true => quote!(__balise_row.#ident.as_mut()),
            false => quote!(::core::option::Option::Some(&mut __balise_row.#ident)),
        };
        relation_values.push(quote! {
            #ident: #private::orm::ToOne::new(|__balise_row: &mut #name| #slot)
        });
        // The other side of a `HasMany<Self>` on the target: when one field leads there.
        let target_name = last_ident(target).map(|i| i.to_string());
        let alone = belongs
            .iter()
            .filter(|(_, other, _)| last_ident(other).map(|i| i.to_string()) == target_name)
            .count()
            == 1;
        if alone {
            let parent_scope = match through.as_deref() == Some(ident.unraw().to_string().as_str())
            {
                true => quote!(#private::orm::Free),
                false => relation_scope.clone(),
            };
            parents.push(quote! {
                impl #private::orm::Parent<#target> for #name {
                    type Scope = #parent_scope;
                    fn key() -> #private::orm::Column<#name, #private::orm::Id<#target>> {
                        <#name as #private::orm::Model>::columns().#ident
                    }
                }
            });
        }
    }
    for (ident, child, by) in &has_many {
        let slot =
            quote_spanned!(child.span()=> |__balise_row: &mut #name| &mut __balise_row.#ident);
        // Without `by`, through the one field of the target that refers here: a target
        // without one is reported once, at the field's type.
        let (value, scope) = match by {
            Some(by) => (
                quote_spanned! {by.span()=>
                    #private::orm::ToMany::new(<#child as #private::orm::Model>::columns().#by, #slot)
                },
                quote!(<#child as #private::orm::Model>::RelationScope),
            ),
            None => (
                // The path written here, not `#private`, so that the error has this span.
                quote_spanned!(child.span()=> ::balise::__private::orm::ToMany::by_parent(#slot)),
                quote!(#private::orm::Via<#name>),
            ),
        };
        relation_fields.push(quote_spanned! {child.span()=>
            pub #ident: #private::orm::ToMany<#name, #child, #private::orm::Unbounded, #scope>
        });
        // The same relation in `.order_by(|p| p.visits.min(…).asc())`: its columns are read
        // when it is used, a model related to itself would build them forever.
        columns_fields.push(quote_spanned! {child.span()=>
            pub #ident: #private::orm::Related<#name, #child, #scope>
        });
        // Through the relation, which reports a target without a field that refers here once.
        columns_values.push(quote_spanned! {child.span()=>
            #ident: #private::orm::Related::new(
                || <#name as #private::orm::Model>::relations().#ident.foreign_key()
            )
        });
        relation_values.push(quote! { #ident: #value });
    }
    let relation_idents: Vec<&Ident> = belongs
        .iter()
        .map(|(ident, ..)| ident)
        .chain(has_many.iter().map(|(ident, ..)| ident))
        .collect();
    let relations_doc =
        format!("The relations of `{name}`, as the closure of `.with()` receives them.");

    // The factory: a row of fake values, its parents created when it is written.
    let parent_creations =
        belongs
            .iter()
            .filter(|(_, _, optional)| !optional)
            .map(|(ident, target, _)| {
                let owner = match through.as_deref() == Some(ident.unraw().to_string().as_str()) {
                    true => quote!(owner),
                    false => quote!(::core::option::Option::None),
                };
                quote! {
                    if __balise_row.#ident.is_unset() {
                        let parent = #private::orm::Fake::<#target>::new()
                            .owner_bits(#owner)
                            .create(db)
                            .await?;
                        __balise_row.#ident = parent.id.into();
                    }
                }
            });
    let own = match &owner {
        Owner::By(user) => {
            let field = fields
                .iter()
                .find(|f| generic_of(&f.ty, "BelongsTo").and_then(last_ident) == Some(user))
                .and_then(|f| f.ident.clone())
                .expect("checked above");
            quote!(row.#field = #private::orm::Id::<#user>::from_bits(owner).into();)
        }
        _ => quote!(let _ = (row, owner);),
    };
    let filler = format_ident!("__BALISE_FILLER_{}", snake.to_uppercase());
    let fake_doc = format!(
        "A factory of `{name}`: a valid row of fake values, realistic for each field's name, written by `.create(db)`, which creates the rows it refers to unless they are given. `{name}::fake().set(|r| …).create(db)`. Dev and test builds only. Emails and URLs use the reserved domains `example.com`, `example.org` or `example.net`, so a fake value never lands on a real domain. A rule that accepts only other domains, such as a company address, is set with `#[field(fake = …)]`."
    );
    let factory = quote! {
        #private::fakes! {
            impl #private::orm::FakeModel for #name {
                fn fake_row(faker: &mut #private::fake::Faker) -> #name {
                    #[allow(unused_imports)]
                    use #private::fake::{FakeField as _, NoFake as _};
                    #name { #(#fake_values),* }
                }

                #[allow(unused_variables)]
                fn own(row: &mut #name, owner: u128) {
                    #own
                }

                #[allow(unused_variables)]
                fn parents(
                    __balise_row: &mut #name,
                    db: #private::orm::Db,
                    owner: ::core::option::Option<u128>,
                ) -> ::core::pin::Pin<::std::boxed::Box<
                    dyn ::core::future::Future<
                        Output = ::core::result::Result<(), #private::Error>,
                    > + ::core::marker::Send + '_,
                >> {
                    ::std::boxed::Box::pin(async move {
                        #(#parent_creations)*
                        ::core::result::Result::Ok(())
                    })
                }
            }

            impl #name {
                #[doc = #fake_doc]
                pub fn fake<'a>() -> #private::orm::Fake<'a, #name> {
                    #private::orm::Fake::new()
                }
            }

            impl ::core::convert::From<&#name> for #private::orm::Owner<#name> {
                fn from(row: &#name) -> #private::orm::Owner<#name> {
                    #private::orm::Owner::trusted(row.id, "a row of a test or a dataset")
                }
            }

            #private::orm::__register_filler!(#filler, #name);
        }
    };

    let vis = &input.vis;
    let words = snake.replace('_', " ");
    let id_expected = format!("{words} id (`{prefix}_…`)");
    let registration = format_ident!("__BALISE_MODEL_{}", snake.to_uppercase());
    let expected_rows = match expected_rows {
        Some(rows) => quote!(::core::option::Option::Some(#rows)),
        None => quote!(::core::option::Option::None),
    };
    let fields_fn = format_ident!("__balise_fields_{}", snake);
    let id_doc = format!("The id of a `{name}`: `{prefix}_01jb8xk3m2f7q9t0v5n6c4d2ha`.");
    let columns_struct = format_ident!("{}Columns", name);
    let key_columns_struct = format_ident!("{}KeyColumns", name);
    let columns_doc =
        format!("The columns of `{name}`, as the closures of its queries receive them.");
    let new_struct = format_ident!("New{}", name);
    let new_doc = format!(
        "A new `{name}`, for `{name}::create(db, {new_struct} {{ … }})`: every field but the id, the timestamps, which Balise fills in, and those with a default, set with `.with_<field>(…)`."
    );
    // With defaults: `NewOrder { … }.with_status(…)` gives an `OrderInsert`, which takes more.
    let insert = (!defaults.is_empty()).then(|| {
        let insert_struct = format_ident!("{}Insert", name);
        let insert_doc = format!(
            "A new `{name}` with fields set over their defaults: `{new_struct} {{ … }}.with_<field>(…)`, for `{name}::create`."
        );
        let on_new = defaults.iter().map(|(ident, ty, with)| {
            let doc = format!("Sets `{ident}`, which has a default.");
            quote! {
                #[doc = #doc]
                pub fn #with(self, #ident: #ty) -> #insert_struct {
                    #insert_struct(#private::orm::NewRow::into_model(self)).#with(#ident)
                }
            }
        });
        let on_insert = defaults.iter().map(|(ident, ty, with)| {
            let doc = format!("Sets `{ident}`, which has a default.");
            quote! {
                #[doc = #doc]
                pub fn #with(mut self, #ident: #ty) -> #insert_struct {
                    self.0.#ident = #ident;
                    self
                }
            }
        });
        quote! {
            impl #new_struct {
                #(#on_new)*
            }

            #[doc = #insert_doc]
            #vis struct #insert_struct(#name);

            impl #insert_struct {
                #(#on_insert)*
            }

            impl #private::orm::NewRow for #insert_struct {
                type Model = #name;
                fn into_model(self) -> #name {
                    self.0
                }
            }
        }
    });
    let rules_impl = quote! {
        impl #private::ModelRules for #name {
            const RULES: &'static [#private::FieldRules] = &[#(#model_rules),*];
            const UNIQUE: &'static [&'static str] = &[#(#unique_names),*];
        }
    };
    let condition_checks = (!condition_checks.is_empty()).then(|| {
        quote! {
            // The value of each condition is of its field's type: checked here, never run.
            const _: () = {
                #(#condition_checks)*
            };
        }
    });
    let rule_checks = (!rule_checks.is_empty()).then(|| {
        quote! {
            // The rules of each field apply to its type: checked here, never called.
            const _: fn(&#name) = |__balise_row| {
                #(#rule_checks)*
            };
        }
    });
    Ok(quote! {
        #[doc = #id_doc]
        #vis type #id_alias = #private::orm::Id<#name>;

        #stamped

        impl #private::orm::Model for #name {
            const TABLE: &'static str = #table;
            const PREFIX: &'static str = #prefix;
            const NAME: &'static str = #words;
            const RUST_NAME: &'static str = #model_name;
            const ID_EXPECTED: &'static str = #id_expected;
            const COLUMNS: &'static [&'static str] = &[#(#column_names),*];
            const UPDATED_AT: ::core::option::Option<usize> = #updated_at;
            const CASTS: &'static [(&'static str, &'static str)] = &[#(#casts),*];
            type Columns = #columns_struct;
            fn columns() -> #columns_struct {
                #columns_struct { #(#columns_values),* }
            }
            type KeyColumns = #key_columns_struct;
            fn key_columns() -> #key_columns_struct {
                #key_columns_struct { #(#key_columns_values),* }
            }
            type Relations = #relations_struct;
            fn relations() -> #relations_struct {
                #relations_struct { #(#relation_values),* }
            }
            type RelationScope = #relation_scope;
            fn from_row(
                values: ::std::vec::Vec<#private::Stored>,
            ) -> ::core::result::Result<Self, ::std::string::String> {
                let mut values = values.into_iter();
                ::core::result::Result::Ok(#name { #(#reads),* })
            }
            fn to_row(&self) -> ::std::vec::Vec<#private::Stored> {
                ::std::vec![#(#writes),*]
            }
            fn row_id(&self) -> #private::orm::Id<Self> {
                self.id
            }
            #[allow(unused_variables)]
            fn keep_loaded(&mut self, before: Self) {
                #(#private::orm::Relation::keep(&mut self.#relation_idents, before.#relation_idents);)*
            }
            fn duplicate(&self) -> Self {
                #[allow(unused_mut)]
                let mut copy = <Self as #private::orm::Model>::from_row(
                    <Self as #private::orm::Model>::to_row(self),
                )
                .expect("a row reads back its own values");
                #(copy.#relation_idents = ::core::clone::Clone::clone(&self.#relation_idents);)*
                copy
            }
        }

        #[doc = #new_doc]
        #vis struct #new_struct {
            #(#new_fields),*
        }

        impl #private::orm::NewRow for #new_struct {
            type Model = #name;
            #[allow(unused_variables)]
            fn into_model(self) -> #name {
                let __balise_now = #private::DateTime::now();
                #name { #(#new_values),* }
            }
        }

        #insert
        #factory
        #rules_impl
        #rule_checks
        #condition_checks

        #[doc = #columns_doc]
        #[doc(hidden)]
        #vis struct #columns_struct {
            #(#columns_fields),*
        }

        #[doc(hidden)]
        #[allow(dead_code)]
        #vis struct #key_columns_struct {
            #(#key_columns_fields),*
        }

        #(#key_impls)*

        #[doc = #relations_doc]
        #[doc(hidden)]
        // A relation the app never loads with `.with()` is never read.
        #[allow(dead_code)]
        #vis struct #relations_struct {
            #(#relation_fields),*
        }

        #(#parents)*

        #public

        // A model is never sent as it is: deriving `Output` on it too conflicts here.
        impl #private::AModelIsNeverAnOutput for #name {}

        #owned
        #owner_checks

        fn #fields_fn() -> ::std::vec::Vec<#private::orm::FieldInfo> {
            ::std::vec![#(#infos),*]
        }

        #private::orm::__register_model!(#registration, #private::orm::ModelInfo {
            name: #model_name,
            table: #table,
            prefix: #prefix,
            ownership: #ownership,
            fields: #fields_fn,
            indexes: &[#(#indexes),*],
            file: ::core::file!(),
            line: ::core::line!(),
            expected_rows: #expected_rows,
        });
    })
}

/// A number of rows as a model declares it: `500`, `250k`, `1.5M`, `2G`. A whole number
/// of rows, at least one.
fn rows(text: &str) -> Option<u64> {
    let (number, scale) = match text.trim().char_indices().last()? {
        (at, 'k') => (&text.trim()[..at], 1e3),
        (at, 'M') => (&text.trim()[..at], 1e6),
        (at, 'G') => (&text.trim()[..at], 1e9),
        _ => (text.trim(), 1.0),
    };
    let valid = !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit() || c == '.')
        && number.matches('.').count() <= 1
        && !number.starts_with('.')
        && !number.ends_with('.');
    let rows = number.parse::<f64>().ok().filter(|_| valid)? * scale;
    (rows >= 1.0 && rows.fract() == 0.0).then_some(rows as u64)
}

/// What `#[field(…)]` declares on one field.
#[derive(Default)]
struct FieldDeclaration {
    column: Option<LitStr>,
    rules: FieldRules,
    /// `password_length`, on `password_hash`.
    password: FieldRules,
    unique: Option<Ident>,
    default: Option<Expr>,
    fake: Option<Expr>,
    on_delete: Option<Ident>,
    check: Option<LitStr>,
    constraint: Option<LitStr>,
    sql_type: Option<LitStr>,
}

/// The options of `#[model(…)]`, as the error lists them; a test keeps them equal to the
/// `balise search` entries of the derive.
const MODEL_ATTRIBUTES: &str =
    "`table`, `prefix`, `owned_by`, `owned_through`, `public` or `expected_rows`";

/// The option of `#[relation(…)]`, as the error lists it.
const RELATION_ATTRIBUTES: &str = "`by = <field>`";

const FIELD_ATTRIBUTES: &str = "`column = \"…\"`, `min`, `max`, `length(min = …, max = …)`, `password_length(min = …, max = …)`, `email`, `url`, `refuse(ends_with(\"…\"), message = \"…\")`, `unique`, `default = …`, `fake = …`, `on_delete = restrict | cascade | set_null`, `check = \"…\"`, `constraint = \"…\"`, `sql_type = \"…\"`";

impl FieldDeclaration {
    fn parse(field: &syn::Field) -> syn::Result<FieldDeclaration> {
        let mut declared = FieldDeclaration::default();
        let float = is_float(&field.ty);
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("field")) {
            attr.parse_nested_meta(|meta| {
                let unknown = || {
                    invalid(
                        meta.path.span(),
                        &format!("unknown attribute; expected {FIELD_ATTRIBUTES}"),
                    )
                };
                let Some(key) = meta.path.get_ident().cloned() else {
                    return Err(unknown());
                };
                if key == "password_length" {
                    if field.ident.as_ref().is_none_or(|i| i != "password_hash") {
                        return Err(invalid(
                            key.span(),
                            "`password_length` goes on `password_hash`, the hash of the password it is the length of",
                        ));
                    }
                    declared.password.rule(&meta, &key, false, "Model")?;
                    return Ok(());
                }
                if declared.rules.rule(&meta, &key, float, "Model")? {
                    return Ok(());
                }
                let twice = || invalid(key.span(), &format!("`{key}` is declared twice"));
                match key.to_string().as_str() {
                    "column" => {
                        if declared.column.replace(meta.value()?.parse()?).is_some() {
                            return Err(twice());
                        }
                    }
                    "unique" => {
                        if declared.unique.replace(key.clone()).is_some() {
                            return Err(twice());
                        }
                    }
                    "default" => {
                        let value: Expr = meta.value()?.parse()?;
                        let value = match value {
                            Expr::Lit(mut lit) => {
                                lit.lit = crate::input::float_if(lit.lit, float);
                                Expr::Lit(lit)
                            }
                            value => value,
                        };
                        if declared.default.replace(value).is_some() {
                            return Err(twice());
                        }
                    }
                    "fake" => {
                        let value: Expr = meta.value()?.parse()?;
                        let value = match value {
                            Expr::Lit(mut lit) => {
                                lit.lit = crate::input::float_if(lit.lit, float);
                                Expr::Lit(lit)
                            }
                            value => value,
                        };
                        if declared.fake.replace(value).is_some() {
                            return Err(twice());
                        }
                    }
                    "on_delete" => {
                        let rule: Ident = meta.value()?.parse()?;
                        if !["restrict", "cascade", "set_null"].contains(&rule.to_string().as_str())
                        {
                            return Err(invalid(
                                rule.span(),
                                "`on_delete` is `restrict` (the default), `cascade` or `set_null`",
                            ));
                        }
                        if declared.on_delete.replace(rule).is_some() {
                            return Err(twice());
                        }
                    }
                    "check" => {
                        if declared.check.replace(meta.value()?.parse()?).is_some() {
                            return Err(twice());
                        }
                    }
                    "constraint" => {
                        if declared
                            .constraint
                            .replace(meta.value()?.parse()?)
                            .is_some()
                        {
                            return Err(twice());
                        }
                    }
                    "sql_type" => {
                        let lit: LitStr = meta.value()?.parse()?;
                        let text = matches!(
                            last_ident(generic_of(&field.ty, "Option").unwrap_or(&field.ty))
                                .map(|i| i.to_string())
                                .as_deref(),
                            Some("String")
                        );
                        if !text {
                            return Err(invalid(
                                lit.span(),
                                "a field with `sql_type` is a `String` (or `Option<String>`), read and written as text, which PostgreSQL converts",
                            ));
                        }
                        if declared.sql_type.replace(lit).is_some() {
                            return Err(twice());
                        }
                    }
                    "one_of" => {
                        return Err(invalid(
                            key.span(),
                            "a model stores a fixed set of values as an enum that derives `Enum`",
                        ));
                    }
                    _ => return Err(unknown()),
                }
                Ok(())
            })?;
        }
        declared.rules.met(declared.default.as_ref(), field)?;
        declared.password.met(None, field)?;
        Ok(declared)
    }
}

/// A key declared on the model.
struct SeenKey {
    unique: bool,
    columns: Vec<String>,
    when: String,
    span: Span,
}

/// What `#[unique(…)]` and `#[index(…)]` hold: the fields of the key, then `when(…)`.
struct KeyAttribute {
    fields: Vec<Ident>,
    has_when: bool,
    when: Vec<KeyCondition>,
}

/// `is_cover = true`, `deleted_at != None`, `status = Status::Active`.
struct KeyCondition {
    field: Ident,
    not: bool,
    value: ConditionValue,
}

enum ConditionValue {
    Bool(syn::LitBool),
    Null(Span),
    /// `Status::Active`.
    Variant(syn::Path),
}

impl KeyAttribute {
    /// The conditions as text, to tell two keys apart.
    fn when_text(&self) -> String {
        self.when
            .iter()
            .map(|c| {
                let value = match &c.value {
                    ConditionValue::Bool(b) => b.value.to_string(),
                    ConditionValue::Null(_) => "None".into(),
                    ConditionValue::Variant(path) => quote!(#path).to_string(),
                };
                format!("{}{}{value}", c.field, if c.not { "!=" } else { "=" })
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }
}

impl syn::parse::Parse for KeyAttribute {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let mut key = KeyAttribute {
            fields: Vec::new(),
            has_when: false,
            when: Vec::new(),
        };
        while !input.is_empty() {
            let field: Ident = input.parse()?;
            if field == "when" && input.peek(syn::token::Paren) {
                if key.has_when {
                    return Err(invalid(field.span(), "`when(…)` is given once"));
                }
                key.has_when = true;
                let inner;
                syn::parenthesized!(inner in input);
                while !inner.is_empty() {
                    key.when.push(inner.parse()?);
                    if inner.is_empty() {
                        break;
                    }
                    inner.parse::<syn::Token![,]>()?;
                }
                if !input.is_empty() {
                    return Err(invalid(
                        input.span(),
                        "`when(…)` is the last item of the key",
                    ));
                }
                break;
            }
            key.fields.push(field);
            if input.is_empty() {
                break;
            }
            input.parse::<syn::Token![,]>()?;
        }
        Ok(key)
    }
}

impl syn::parse::Parse for KeyCondition {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        let field: Ident = input.parse()?;
        let not = if input.peek(syn::Token![!=]) {
            input.parse::<syn::Token![!=]>()?;
            true
        } else if input.peek(syn::Token![=]) {
            input.parse::<syn::Token![=]>()?;
            false
        } else {
            return Err(invalid(
                input.span(),
                "a condition compares a field: `is_cover = true`, `status != Status::Archived`",
            ));
        };
        let value = if input.peek(syn::LitBool) {
            ConditionValue::Bool(input.parse()?)
        } else {
            let path: syn::Path = input.parse()?;
            if path.is_ident("None") {
                ConditionValue::Null(path.span())
            } else if path.segments.len() >= 2 {
                ConditionValue::Variant(path)
            } else {
                return Err(invalid(
                    path.span(),
                    "a condition compares to `true`, `false`, `None` or a variant of an enum, `Status::Active`",
                ));
            }
        };
        Ok(KeyCondition { field, not, value })
    }
}

/// The index and column of the field `field`; none for a field without one.
fn field_column_of(field_columns: &[(String, String)], field: &Ident) -> Option<(usize, String)> {
    let field = field.unraw().to_string();
    field_columns
        .iter()
        .enumerate()
        .find(|(_, (name, _))| *name == field)
        .map(|(index, (_, column))| (index, column.clone()))
}

/// The column of the field `field`; none for a field without one.
fn column_names_of(field_columns: &[(String, String)], field: &Ident) -> Option<String> {
    field_column_of(field_columns, field).map(|(_, column)| column)
}

/// Permutations of `items` for up to 4 columns; declared order only beyond that to avoid
/// factorial growth in generated `Key` impls.
fn key_permutations(items: &[usize]) -> Vec<Vec<usize>> {
    if items.len() <= 1 || items.len() > 4 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for (i, &first) in items.iter().enumerate() {
        let rest: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, &v)| v)
            .collect();
        for mut tail in key_permutations(&rest) {
            let mut perm = Vec::with_capacity(items.len());
            perm.push(first);
            perm.append(&mut tail);
            out.push(perm);
        }
    }
    out
}

/// Words of SQL a `check` uses besides columns: operators, literals, and what follows `::`
/// or precedes `(`, types and functions.
const CHECK_WORDS: &[&str] = &[
    "and",
    "or",
    "not",
    "null",
    "is",
    "in",
    "like",
    "ilike",
    "glob",
    "similar",
    "to",
    "between",
    "true",
    "false",
    "case",
    "when",
    "then",
    "else",
    "end",
    "escape",
    "collate",
    "distinct",
    "from",
    "any",
    "all",
    "some",
    "current_date",
    "current_time",
    "current_timestamp",
    "interval",
];

/// The first word of `check` that is no column, when there is one.
fn unknown_column(check: &str, columns: &[String]) -> Option<String> {
    let chars: Vec<char> = check.chars().collect();
    let mut i = 0;
    let mut previous = ' ';
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            // A quoted text, or a quoted name.
            let quote = c;
            let start = i + 1;
            i += 1;
            while i < chars.len() && chars[i] != quote {
                i += 1;
            }
            if quote == '"' {
                let word: String = chars[start..i.min(chars.len())].iter().collect();
                if !columns.contains(&word) {
                    return Some(word);
                }
            }
            i += 1;
            previous = quote;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let next = chars[i..].iter().find(|c| !c.is_whitespace());
            let cast = previous == ':';
            let call = next == Some(&'(');
            let known = CHECK_WORDS.contains(&word.to_lowercase().as_str());
            if !cast && !call && !known && !columns.contains(&word) {
                return Some(word);
            }
            previous = 'a';
            continue;
        }
        if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                i += 1;
            }
            previous = '0';
            continue;
        }
        if !c.is_whitespace() {
            previous = c;
        }
        i += 1;
    }
    None
}

/// `order_line` gives `order_lines`, `category` gives `categories`, `address` gives
/// `addresses`. An irregular plural is set with `#[model(table = "people")]`.
fn plural(snake: &str) -> String {
    let consonant_y =
        snake.ends_with('y') && !snake[..snake.len() - 1].ends_with(['a', 'e', 'i', 'o', 'u']);
    if consonant_y {
        format!("{}ies", &snake[..snake.len() - 1])
    } else if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| snake.ends_with(end))
    {
        format!("{snake}es")
    } else {
        format!("{snake}s")
    }
}

/// As TypeID allows: lowercase letters and `_`, starting and ending with a letter.
fn valid_prefix(prefix: &str) -> bool {
    !prefix.is_empty()
        && prefix.len() <= 63
        && prefix.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        && !prefix.starts_with('_')
        && !prefix.ends_with('_')
}

/// The last segment of a type's path: `DateTime` for `balise::DateTime`.
fn last_ident(ty: &Type) -> Option<&Ident> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|s| &s.ident),
        _ => None,
    }
}

/// `T` of `Wrapper<T>`, when the type is that wrapper.
fn generic_of<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident != wrapper {
        return None;
    }
    match &last.arguments {
        PathArguments::AngleBracketed(args) => match args.args.first()? {
            GenericArgument::Type(inner) => Some(inner),
            _ => None,
        },
        _ => None,
    }
}

/// An integer type no database integer holds, also inside `Option`.
fn too_large(ty: &Type) -> Option<String> {
    if let Some(inner) = generic_of(ty, "Option") {
        return too_large(inner);
    }
    let ident = last_ident(ty)?.to_string();
    ["u64", "usize", "u128", "i128"]
        .contains(&ident.as_str())
        .then_some(ident)
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0029, &[("reason", reason)], &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_rows_read_as_numbers() {
        assert_eq!(rows("500"), Some(500));
        assert_eq!(rows("250k"), Some(250_000));
        assert_eq!(rows("1.5M"), Some(1_500_000));
        assert_eq!(rows("2G"), Some(2_000_000_000));
        for wrong in ["", "k", "1T", "-5k", "1.2.3M", ".5M", "many", "0", "0.5"] {
            assert_eq!(rows(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn tables_are_plural() {
        assert_eq!(plural("order"), "orders");
        assert_eq!(plural("order_line"), "order_lines");
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural("day"), "days");
        assert_eq!(plural("address"), "addresses");
        assert_eq!(plural("box"), "boxes");
    }

    #[test]
    fn a_check_names_columns_only() {
        let columns = ["quantity".to_string(), "status".to_string()];
        assert_eq!(unknown_column("quantity > 0", &columns), None);
        assert_eq!(
            unknown_column(
                "status IN ('paid', 'sent') AND length(status) < 10",
                &columns
            ),
            None
        );
        assert_eq!(unknown_column("quantity::bigint >= 1.5", &columns), None);
        assert_eq!(unknown_column("qty > 0", &columns), Some("qty".to_string()));
        assert_eq!(
            unknown_column("\"Quantity\" > 0", &columns),
            Some("Quantity".to_string())
        );
    }

    #[test]
    fn prefixes_follow_typeid() {
        assert!(valid_prefix("order_line"));
        assert!(!valid_prefix("Order") && !valid_prefix("_order") && !valid_prefix("ord2"));
    }
}
