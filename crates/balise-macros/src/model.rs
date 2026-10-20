//! `#[derive(Model)]`: a struct stored in a table. It writes the alias of its id (`OrderId`),
//! implements `Model`, and registers each field with its column and shape for the schema.
//!
//! What can be checked from the declaration alone is checked here, with the span of the
//! mistake: the id, the timestamps, integers too large for a database, and who owns the rows.

use balise_core::error_codes::CMP0029;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{DeriveInput, GenericArgument, Ident, LitStr, PathArguments, Type};

use crate::enums::snake_case;
use crate::error;
use crate::input::named_fields;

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
                if declared(&owner) {
                    return Err(invalid(meta.path.span(), "who owns the rows is said once"));
                }
                let ident: Ident = meta.value()?.parse()?;
                owner = match meta.path.is_ident("owned_by") {
                    true => Owner::By(ident),
                    false => Owner::Through(ident),
                };
            } else if meta.path.is_ident("public") {
                if declared(&owner) {
                    return Err(invalid(meta.path.span(), "who owns the rows is said once"));
                }
                owner = Owner::Public;
            } else {
                return Err(invalid(
                    meta.path.span(),
                    "unknown attribute; expected `table`, `prefix`, `owned_by`, `owned_through` or `public`",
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
    let mut columns_fields = Vec::new();
    let mut columns_values = Vec::new();
    let mut column_names = Vec::new();
    let mut reads = Vec::new();
    let mut writes = Vec::new();
    let mut new_fields = Vec::new();
    let mut new_values = Vec::new();
    let mut updated_at = quote!(::core::option::Option::None);
    let mut user_field = None;
    for (index, field) in fields.iter().enumerate() {
        let ident = field.ident.as_ref().expect("named fields");
        let field_name = ident.unraw().to_string();
        let ty = &field.ty;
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
        let target = generic_of(ty, "BelongsTo").and_then(last_ident);
        if target.is_some_and(|t| t == "User") {
            user_field = Some(ident.clone());
        }
        let mut column = match target {
            Some(_) => format!("{field_name}_id"),
            None => field_name.clone(),
        };
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("field")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("column") {
                    column = meta.value()?.parse::<LitStr>()?.value();
                    Ok(())
                } else {
                    Err(invalid(
                        meta.path.span(),
                        "unknown attribute; expected `column = \"…\"`",
                    ))
                }
            })?;
        }
        infos.push(quote_spanned! {ty.span()=>
            #private::orm::FieldInfo {
                name: #field_name,
                column: #column,
                shape: <#ty as #private::Shaped>::shape(),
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
        column_names.push(column.clone());
        // At the field's type: a type Balise cannot store is reported once, there.
        reads.push(quote_spanned! {ty.span()=>
            #ident: #private::orm::field(&mut values, #field_name, <#ty as #private::Shaped>::load)?
        });
        writes.push(quote_spanned! {ty.span()=> <#ty as #private::Shaped>::store(&self.#ident) });
        // The id and the timestamps are Balise's: a new row has the others.
        match field_name.as_str() {
            "id" => new_values.push(quote! { #ident: #private::orm::Id::new() }),
            "created_at" | "updated_at" => {
                if field_name == "updated_at" {
                    updated_at = quote!(::core::option::Option::Some(#index));
                }
                new_values.push(quote! { #ident: __balise_now })
            }
            _ => {
                let docs = field.attrs.iter().filter(|a| a.path().is_ident("doc"));
                new_fields.push(quote! { #(#docs)* pub #ident: #ty });
                new_values.push(quote! { #ident: self.#ident });
            }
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
    let column_of = |field: &Ident| {
        fields
            .iter()
            .zip(&column_names)
            .find(|(f, _)| f.ident.as_ref().is_some_and(|i| i.unraw() == field.unraw()))
            .map(|(_, column)| column.clone())
    };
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
    let public = match owner {
        Owner::By(_) | Owner::Through(_) => quote!(),
        _ => quote!(impl #private::orm::Public for #name {}),
    };

    let vis = &input.vis;
    let words = snake.replace('_', " ");
    let id_expected = format!("{words} id (`{prefix}_…`)");
    let model_name = name.to_string();
    let registration = format_ident!("__BALISE_MODEL_{}", snake.to_uppercase());
    let fields_fn = format_ident!("__balise_fields_{}", snake);
    let id_doc = format!("The id of a `{name}`: `{prefix}_01jb8xk3m2f7q9t0v5n6c4d2ha`.");
    let columns_struct = format_ident!("{}Columns", name);
    let columns_doc =
        format!("The columns of `{name}`, as the closures of its queries receive them.");
    let new_struct = format_ident!("New{}", name);
    let new_doc = format!(
        "A new `{name}`, for `{name}::create(db, {new_struct} {{ … }})`: every field but the id and the timestamps, which Balise fills in."
    );
    Ok(quote! {
        #[doc = #id_doc]
        #vis type #id_alias = #private::orm::Id<#name>;

        impl #private::orm::Model for #name {
            const TABLE: &'static str = #table;
            const PREFIX: &'static str = #prefix;
            const NAME: &'static str = #words;
            const RUST_NAME: &'static str = #model_name;
            const ID_EXPECTED: &'static str = #id_expected;
            const COLUMNS: &'static [&'static str] = &[#(#column_names),*];
            const UPDATED_AT: ::core::option::Option<usize> = #updated_at;
            type New = #new_struct;
            type Columns = #columns_struct;
            fn columns() -> #columns_struct {
                #columns_struct { #(#columns_values),* }
            }
            fn from_row(
                values: ::std::vec::Vec<#private::Stored>,
            ) -> ::core::result::Result<Self, ::std::string::String> {
                let mut values = values.into_iter();
                ::core::result::Result::Ok(#name { #(#reads),* })
            }
            fn to_row(&self) -> ::std::vec::Vec<#private::Stored> {
                ::std::vec![#(#writes),*]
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

        #[doc = #columns_doc]
        #[doc(hidden)]
        #vis struct #columns_struct {
            #(#columns_fields),*
        }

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
            file: ::core::file!(),
            line: ::core::line!(),
        });
    })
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
    fn tables_are_plural() {
        assert_eq!(plural("order"), "orders");
        assert_eq!(plural("order_line"), "order_lines");
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural("day"), "days");
        assert_eq!(plural("address"), "addresses");
        assert_eq!(plural("box"), "boxes");
    }

    #[test]
    fn prefixes_follow_typeid() {
        assert!(valid_prefix("order_line"));
        assert!(!valid_prefix("Order") && !valid_prefix("_order") && !valid_prefix("ord2"));
    }
}
