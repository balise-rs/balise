//! `#[derive(Input)]`: reads a struct from a JSON body or a query string, with its rules.
//!
//! The generated code reads each field through `Fields`, checks its rules, and gathers every
//! error before answering, so that a client can fix all of them at once.

use balise_core::error_codes::{CMP0008, CMP0017, CMP0046, CMP0063};
use balise_core::input::Match;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Expr, Fields, Ident, Lit, LitInt, LitStr};

use crate::error;

const FIELD_ATTRIBUTES: &str = "`min`, `max`, `length(min = …, max = …)`, `email`, `url`, `refuse(ends_with(\"…\"), message = \"…\")`, `one_of(\"a\", \"b\")`, `default = …`, `fake = …`, `secret`, `rename = \"…\"`, and for files `max_size = …`, `types(…)`, `max_count = …`";
const STRUCT_ATTRIBUTES: &str = "`model = …`, `allow_unknown_fields`, `at_least_one(a, b, …)`";

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let fields = named_fields(&input, "Input")?;

    let mut model = None;
    let mut allow_unknown = false;
    let mut groups: Vec<Vec<Ident>> = Vec::new();
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("input")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("model") {
                model = Some(meta.value()?.parse::<syn::Path>()?);
            } else if meta.path.is_ident("allow_unknown_fields") {
                allow_unknown = true;
            } else if meta.path.is_ident("at_least_one") {
                let mut group = Vec::new();
                meta.parse_nested_meta(|field| {
                    match field.path.get_ident() {
                        Some(ident) => group.push(ident.clone()),
                        None => {
                            return Err(invalid(
                                field.path.span(),
                                "Input",
                                "`at_least_one` lists field names: `at_least_one(url, content)`",
                            ));
                        }
                    }
                    Ok(())
                })?;
                groups.push(group);
            } else {
                return Err(unknown(&meta, "Input", STRUCT_ATTRIBUTES));
            }
            Ok(())
        })?;
    }

    // The model it is linked to, as its description names it.
    let model_name = match &model {
        Some(path) => {
            let name = path.segments.last().map(|s| s.ident.to_string());
            quote!(::core::option::Option::Some(#name))
        }
        None => quote!(::core::option::Option::None),
    };

    let linked_model = model
        .as_ref()
        .and_then(|path| path.segments.last())
        .map(|segment| segment.ident.to_string());
    let private = quote!(::balise::__private);
    let mut reads = Vec::new();
    let mut locals = Vec::new();
    let mut idents = Vec::new();
    let mut wire_names = Vec::new();
    let mut rust_names = Vec::new();
    let mut seen_wire: Vec<(String, String)> = Vec::new();
    let mut seen_camel: Vec<(String, String)> = Vec::new();
    let mut files = Vec::new();
    let mut fake_span: Option<Span> = None;
    let mut patches = Vec::new();
    let mut own_rules = Vec::new();
    let mut fakes = Vec::new();
    let mut described = Vec::new();
    let mut links = Vec::new();
    let mut members: Vec<Member> = Vec::new();
    let input_name = name.to_string();
    for field in fields {
        let ident = field.ident.as_ref().expect("named fields");
        let ty = &field.ty;
        let rust_name = ident.unraw().to_string();
        let local = format_ident!("__balise_{}", rust_name);
        let rules = FieldRules::parse(field)?;
        let (wire_name, wire_span) = match &rules.rename {
            Some((_, lit)) => (lit.value(), lit.span()),
            None => (rust_name.clone(), ident.span()),
        };
        if let Some((_, first)) = seen_wire.iter().find(|(wire, _)| *wire == wire_name) {
            return Err(invalid(
                wire_span,
                "Input",
                &format!("two fields read the JSON key `{wire_name}`: `{first}` and `{rust_name}`"),
            ));
        }
        let client_name = camel(&wire_name);
        if let Some((_, first_wire)) = seen_camel.iter().find(|(c, _)| *c == client_name) {
            return Err(invalid(
                wire_span,
                "Input",
                &format!(
                    "two fields become the same client name `{client_name}`: `{first_wire}` and `{wire_name}`"
                ),
            ));
        }
        seen_wire.push((wire_name.clone(), rust_name.clone()));
        seen_camel.push((client_name, wire_name.clone()));
        let file = rules.file(field, &rust_name, &wire_name)?;
        let is_file = file.is_some();

        let read = match &rules.default {
            Some(default) => {
                let default = match default {
                    Expr::Lit(lit) if matches!(lit.lit, Lit::Str(_)) => {
                        quote_spanned!(default.span()=> ::std::string::String::from(#default))
                    }
                    _ => quote!(#default),
                };
                quote_spanned!(ty.span()=> __balise_fields.read_or::<#ty>(#wire_name, || #default))
            }
            None if file.is_some() => {
                quote_spanned!(ty.span()=> __balise_fields.read_file::<#ty>(#wire_name))
            }
            None => quote_spanned!(ty.span()=> __balise_fields.read::<#ty>(#wire_name)),
        };
        let inner = match file {
            Some(_) => quote!(#private::FileField::inner),
            None => quote!(#private::InputField::inner),
        };
        if !is_file {
            links.push(quote_spanned! {ty.span()=>
                (&#private::LinkProbe::<#ty>::new()).links(&#private::join_path(prefix, #wire_name), out);
            });
        }
        described.push(rules.described(
            &private,
            ty,
            &wire_name,
            &rust_name,
            model.as_ref(),
            &file,
        ));
        if let Some(spec) = file {
            files.push(spec);
        }
        let mut checks = rules.checks(&private);
        if rules.any() {
            let data = rules.data(&private);
            own_rules.push(quote!(#private::FieldRules { field: #rust_name, rules: #data }));
        }
        {
            let data = rules.data(&private);
            let inherited = match model.as_ref().filter(|_| !is_file) {
                Some(path) => quote! {
                    #private::fake::inherited(<#path as #private::ModelRules>::RULES, #rust_name)
                },
                None => quote!(&[]),
            };
            if let Some((ident_fake, expr)) = &rules.fake {
                fake_span.get_or_insert(ident_fake.span());
                let own_refused = (!rules.refuse.is_empty()).then(|| {
                    quote! {
                        #private::fake::unrefused(#input_name, #rust_name, #data, &__balise_value);
                    }
                });
                let inherited_refused = model.as_ref().filter(|_| !is_file).map(|_| {
                    quote! {
                        #private::fake::unrefused(#input_name, #rust_name, #inherited, &__balise_value);
                    }
                });
                fakes.push(quote_spanned! {expr.span()=>
                    #ident: {
                        let __balise_value: #ty = #expr;
                        #own_refused
                        #inherited_refused
                        __balise_value
                    }
                });
            } else {
                let unique = match model.as_ref().filter(|_| !is_file) {
                    Some(path) => {
                        quote!(<#path as #private::ModelRules>::UNIQUE.contains(&#rust_name))
                    }
                    None => quote!(false),
                };
                let one_of = rules
                    .one_of
                    .as_ref()
                    .map(|(_, values)| values.clone())
                    .unwrap_or_default();
                fakes.push(quote_spanned! {ty.span()=>
                    #ident: (&#private::fake::Field::<#ty>::new()).make(faker, &#private::fake::Hint {
                        owner: #input_name,
                        field: #rust_name,
                        rules: #data,
                        inherited: #inherited,
                        one_of: &[#(#one_of),*],
                        unique: #unique,
                        sql_type: ::core::option::Option::None,
                    })
                });
            }
        }
        // The model's rules first, then the input's own, which add to them.
        if let Some(path) = model.as_ref().filter(|_| !is_file) {
            checks.insert(
                0,
                quote_spanned!(ty.span()=> #private::rules::inherited(
                    __balise_value,
                    #rust_name,
                    <#path as #private::ModelRules>::RULES,
                )),
            );
        }
        // Without rules, nothing reads the value: a type Balise cannot read is reported once.
        let checks = (!checks.is_empty()).then(|| {
            quote! {
                if let ::core::option::Option::Some(__balise_value) =
                    #local.as_ref().and_then(#inner)
                {
                    #(__balise_fields.check(#wire_name, #checks);)*
                }
            }
        });
        let secret = (rules.secret
            || (wire_name != rust_name && balise_core::log::is_secret(&rust_name)))
        .then(|| quote!(__balise_fields.secret(#wire_name);));
        reads.push(quote! {
            #secret
            let #local = #read;
            #checks
        });
        if is_patch(ty) {
            patches.push(ident);
        }
        members.push(Member {
            rust_name: rust_name.clone(),
            wire_name: wire_name.clone(),
            local: local.clone(),
            optional: is_option(ty),
            default: rules.default.is_some(),
            patch: is_patch(ty),
            file: is_file,
            fake_none: matches!(&rules.fake, Some((_, Expr::Path(p))) if p.path.is_ident("None")),
        });
        locals.push(local);
        idents.push(ident);
        wire_names.push(wire_name);
        rust_names.push(rust_name);
    }

    let groups = check_groups(&groups, &members)?;
    let group_names: Vec<Vec<&str>> = groups
        .iter()
        .map(|group| group.iter().map(|m| m.wire_name.as_str()).collect())
        .collect();
    let group_checks: Vec<TokenStream> = groups
        .iter()
        .zip(&group_names)
        .map(|(group, names)| {
            let locals: Vec<&Ident> = group.iter().map(|m| &m.local).collect();
            quote! {
                if let (#(::core::option::Option::Some(#locals),)*) = (#(&#locals,)*) {
                    __balise_fields.check_group(
                        &[#(#names),*],
                        &[#(#private::rules::given(#locals)),*],
                    );
                }
            }
        })
        .collect();

    if !files.is_empty()
        && let Some(span) = fake_span
    {
        return Err(invalid(
            span,
            "Input",
            "an `Input` with files has no `fake()`",
        ));
    }

    // `#[input(model = …)]` links the input to its model: it inherits the model's rules,
    // registered so that the app refuses an input rule that loosens one, and an input of a
    // partial update applies its `Patch` fields to a row of it, and only them.
    let model = model.map(|path| {
        let apply = (!patches.is_empty()).then(|| {
            let doc = "Sets the fields of `row` that the client sent: each `Patch` field of this input, to the field of the same name. Inside a locked row's update: `order.update(db, |o| input.apply_to(o))`.";
            let applies = patches.iter().map(|ident| {
                quote_spanned! {ident.span()=>
                    #private::apply_patch(&self.#ident, &mut row.#ident);
                }
            });
            quote! {
                impl #name {
                    #[doc = #doc]
                    pub fn apply_to(&self, row: &mut #path) {
                        #(#applies)*
                    }
                }
            }
        });
        let input_name = name.to_string();
        let model_name = path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
            .unwrap_or_default();
        let registration = format_ident!(
            "__BALISE_LINKED_INPUT_{}",
            crate::enums::snake_case(&input_name).to_uppercase()
        );
        quote! {
            #apply
            #private::__register_linked_input!(#registration, #private::LinkedInput {
                name: #input_name,
                model: #model_name,
                model_rules: || <#path as #private::ModelRules>::RULES,
                rules: &[#(#own_rules),*],
                file: ::core::file!(),
                line: ::core::line!(),
            });
        }
    });

    // An input without files is a value too: a field of another input, or a `Json<T>`
    // column, whose fields' errors are named from the field that holds it.
    let nested = files.is_empty().then(|| {
        let expected = format!("an object with the fields of `{name}`");
        quote! {
            impl #private::InputValue for #name {
                fn kind() -> &'static str {
                    "object"
                }

                fn expected() -> ::std::string::String {
                    ::std::string::String::from(#expected)
                }

                fn from_json(value: #private::Value) -> ::core::option::Option<Self> {
                    <Self as #private::InputValue>::read_nested(value, false).ok()
                }

                fn from_text(_: &str) -> ::core::option::Option<Self> {
                    ::core::option::Option::None
                }

                fn links(prefix: &str, out: &mut ::std::vec::Vec<#private::InputLink>) {
                    <Self as #private::Input>::links(prefix, out)
                }

                fn read_nested(
                    value: #private::Value,
                    stored: bool,
                ) -> ::core::result::Result<Self, #private::Problem> {
                    let fields = match stored {
                        true => #private::Fields::from_stored(value),
                        false => #private::Fields::from_json(value),
                    };
                    let fields = fields.map_err(|found| {
                        #private::Problem::not_an_object(::std::string::String::from(#expected), found)
                    })?;
                    <Self as #private::Input>::from_fields(fields).map_err(#private::Problem::Nested)
                }
            }
        }
    });

    // Its description, for `balise introspect` and the generated client: dev builds only.
    let describe = quote! {
        #private::dev! {
            impl #private::describe::DescribeInput for #name {
                fn describe(types: &mut #private::describe::Types) -> #private::describe::Type {
                    let declared = #private::describe::Declared {
                        path: ::core::concat!(::core::module_path!(), "::", #input_name),
                        file: ::core::file!(),
                        line: ::core::line!(),
                    };
                    types.input(declared, #model_name, &[#(&[#(#group_names),*]),*], |types| {
                        #[allow(unused_imports)]
                        use #private::describe::{InputProbe as _, NoInput as _};
                        ::std::vec![#(#described),*]
                    })
                }
            }
        }
    };

    // A valid value of fake data: what an API test sends. An input with files has none.
    let fake = files.is_empty().then(|| {
        let doc = format!(
            "A valid `{name}` of fake values, realistic for each field's name, for tests and seeds: `{name}::fake().set(|i| …)`. Dev and test builds only. A field with `#[input(fake = …)]` gets that value instead of a drawn one. Emails and URLs use the reserved domains `example.com`, `example.org` or `example.net`, so a fake value never lands on a real domain. A field that needs another domain, such as a company address, can be set once with `#[input(fake = …)]` or per test with `.set(|i| …)`. A field that belongs to a unique key of the model the input is linked to (`#[input(model = …)]`) is numbered, so that two fakes never collide; an input without a model cannot know its unique fields, and a test that creates two of them sets those values with `.set(|i| …)`."
        );
        quote! {
            #private::fakes! {
                impl #private::fake::Fake for #name {
                    #[allow(unused_variables)]
                    fn fake(faker: &mut #private::fake::Faker, _: &#private::fake::Hint) -> #name {
                        #[allow(unused_imports)]
                        use #private::fake::{FakeField as _, NoFake as _};
                        #name { #(#fakes),* }
                    }
                }

                impl #private::wire::SendJson for #name {
                    fn write_sent(&self, out: &mut ::std::string::String) {
                        #[allow(unused_imports)]
                        use #private::wire::{NoSend as _, SendField as _};
                        out.push('{');
                        let written = false;
                        #(let written = (&#private::wire::Sent(&self.#idents)).write(out, written, #wire_names);)*
                        let _ = written;
                        out.push('}');
                    }
                }

                impl #name {
                    #[doc = #doc]
                    pub fn fake() -> #name {
                        #private::fake::with(|faker| {
                            <#name as #private::fake::Fake>::fake(
                                faker,
                                &#private::fake::Hint::plain(#input_name, ""),
                            )
                        })
                    }

                    /// Sets fields over its values: `.set(|i| i.quantity = 3)`. Dev and test
                    /// builds only.
                    pub fn set(self, set: impl ::core::ops::FnOnce(&mut #name)) -> #name {
                        #private::fake::set(self, set)
                    }
                }
            }
        }
    });

    let link_self = linked_model.map(|linked| {
        quote! {
            out.push(#private::InputLink {
                path: prefix.to_string(),
                model: #linked,
                fields: &[#((#rust_names, #wire_names)),*],
            });
        }
    });
    let from_text_doc = format!(
        "Reads JSON text as a `{name}`, with its rules, as a request's body is: `{name}::from_json_text(&payload)?`. Text that is not a JSON object is a `422` `VAL0008`, a field that does not pass a `422` `VAL0001` listing each one; `?` answers it."
    );
    Ok(quote! {
        #fake
        #describe
        impl #name {
            #[doc = #from_text_doc]
            pub fn from_json_text(
                text: &str,
            ) -> ::core::result::Result<#name, #private::Error> {
                <#name as #private::Input>::from_json_text(text)
            }
        }
        impl #private::Input for #name {
            const FILES: &'static [#private::FileSpec] = &[#(#files),*];

            fn links(prefix: &str, out: &mut ::std::vec::Vec<#private::InputLink>) {
                #[allow(unused_imports)]
                use #private::{FieldLinks as _, NoFieldLinks as _};
                #link_self
                #(#links)*
            }

            fn from_fields(
                mut __balise_fields: #private::Fields,
            ) -> ::core::result::Result<Self, #private::FieldErrors> {
                #(#reads)*
                #(#group_checks)*
                let __balise_errors = __balise_fields.finish(&[#(#wire_names),*], #allow_unknown);
                match (#(#locals,)*) {
                    (#(::core::option::Option::Some(#locals),)*) if __balise_errors.is_empty() => {
                        ::core::result::Result::Ok(Self { #(#idents: #locals),* })
                    }
                    _ => ::core::result::Result::Err(__balise_errors),
                }
            }
        }
        #nested
        #model
    })
}

/// `unit_price_cents` as `unitPriceCents`, matching the TypeScript client.
fn camel(name: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for (i, c) in name.chars().enumerate() {
        if c == '_' && i > 0 {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// What `at_least_one` needs to know of a field.
struct Member {
    rust_name: String,
    wire_name: String,
    local: Ident,
    optional: bool,
    default: bool,
    patch: bool,
    file: bool,
    /// Its factory is `fake = None`.
    fake_none: bool,
}

/// The groups of `#[input(at_least_one(…))]`, with their fields, or a `CMP0008` on the name
/// that is wrong.
fn check_groups<'a>(
    groups: &[Vec<Ident>],
    members: &'a [Member],
) -> syn::Result<Vec<Vec<&'a Member>>> {
    let bad = |ident: &Ident, reason: &str| invalid(ident.span(), "Input", reason);
    let known: Vec<&str> = members.iter().map(|m| m.rust_name.as_str()).collect();
    let mut found: Vec<Vec<&Member>> = Vec::new();
    for group in groups {
        let mut chosen: Vec<&Member> = Vec::new();
        for ident in group {
            let name = ident.unraw().to_string();
            let Some(member) = members.iter().find(|m| m.rust_name == name) else {
                let suggestion = balise_core::text::closest(&name, &known)
                    .map(|closest| format!("; did you mean `{closest}`?"))
                    .unwrap_or_default();
                return Err(bad(
                    ident,
                    &format!("`at_least_one` names `{name}`, which is not a field{suggestion}"),
                ));
            };
            if chosen.iter().any(|m| m.rust_name == name) {
                return Err(bad(ident, &format!("`at_least_one` names `{name}` twice")));
            }
            let why = if member.file {
                Some("is a file")
            } else if member.patch {
                Some("is a `Patch`, and an update that changes nothing is valid")
            } else if member.default {
                Some("has a default, so it is always given")
            } else if !member.optional {
                Some("is required already; only an `Option<…>` field can be one of several")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(bad(
                    ident,
                    &format!("`at_least_one` names `{name}`, which {why}"),
                ));
            }
            chosen.push(member);
        }
        if chosen.len() < 2 {
            let span = group.first().map_or_else(Span::call_site, Ident::span);
            return Err(invalid(
                span,
                "Input",
                "`at_least_one` needs at least two fields: `at_least_one(url, content)`",
            ));
        }
        let same = |other: &Vec<&Member>| {
            other.len() == chosen.len()
                && chosen
                    .iter()
                    .all(|m| other.iter().any(|o| o.rust_name == m.rust_name))
        };
        if found.iter().any(same) {
            return Err(bad(
                &group[0],
                "`at_least_one` declares the same group twice",
            ));
        }
        if chosen.iter().all(|m| m.fake_none) {
            return Err(bad(
                &group[0],
                "every field of the group has `fake = None`, so `fake()` would not meet `at_least_one`",
            ));
        }
        found.push(chosen);
    }
    Ok(found)
}

/// Whether a type is written `Option<…>`.
fn is_option(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Option"),
        _ => false,
    }
}

/// Whether a field is a `Patch<…>`, which `apply_to` sets.
fn is_patch(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Patch"),
        _ => false,
    }
}

/// The fields of a struct with named fields and no generics, or a `CMP0008` error.
pub(crate) fn named_fields<'a>(
    input: &'a DeriveInput,
    derive: &str,
) -> syn::Result<&'a syn::punctuated::Punctuated<syn::Field, syn::token::Comma>> {
    if !input.generics.params.is_empty() {
        return Err(invalid(
            input.generics.span(),
            derive,
            "it cannot have generics or lifetimes",
        ));
    }
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => Ok(&fields.named),
            _ => Err(invalid(
                input.ident.span(),
                derive,
                "its fields must have names, like `struct CreateOrder { quantity: u32 }`",
            )),
        },
        _ => Err(invalid(
            input.ident.span(),
            derive,
            "it derives on a struct only",
        )),
    }
}

pub(crate) fn invalid(span: Span, derive: &str, reason: &str) -> syn::Error {
    error(
        span,
        CMP0008,
        &[("derive", derive), ("reason", reason)],
        &[],
    )
}

pub(crate) fn unknown(meta: &ParseNestedMeta, derive: &str, expected: &str) -> syn::Error {
    let name = meta
        .path
        .get_ident()
        .map(|i| i.to_string())
        .unwrap_or_default();
    let reason = format!("unknown attribute `{name}`; expected one of {expected}");
    invalid(meta.path.span(), derive, &reason)
}

/// Whether a field holds an `f64`: `f64`, `Option<f64>`, `Patch<f64>`.
pub(crate) fn is_float(ty: &syn::Type) -> bool {
    let syn::Type::Path(path) = ty else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    match &last.arguments {
        syn::PathArguments::None => last.ident == "f64",
        syn::PathArguments::AngleBracketed(args) => {
            matches!(args.args.first(), Some(syn::GenericArgument::Type(inner)) if is_float(inner))
        }
        _ => false,
    }
}

/// The name and the range of the integer type of a field, also inside `Option` and `Patch`:
/// `None` for any other type (a float, a text, an alias or a path, which rustc reports).
/// `usize` and `isize` are 64 bits.
fn integer_range(ty: &syn::Type) -> Option<(String, i128, i128)> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    match &last.arguments {
        syn::PathArguments::None => {
            let name = last.ident.to_string();
            let (low, high) = match name.as_str() {
                "u8" => (0, u8::MAX as i128),
                "u16" => (0, u16::MAX as i128),
                "u32" => (0, u32::MAX as i128),
                "u64" | "usize" => (0, u64::MAX as i128),
                "i8" => (i8::MIN as i128, i8::MAX as i128),
                "i16" => (i16::MIN as i128, i16::MAX as i128),
                "i32" => (i32::MIN as i128, i32::MAX as i128),
                "i64" | "isize" => (i64::MIN as i128, i64::MAX as i128),
                _ => return None,
            };
            Some((name, low, high))
        }
        syn::PathArguments::AngleBracketed(args)
            if last.ident == "Option" || last.ident == "Patch" =>
        {
            match args.args.first() {
                Some(syn::GenericArgument::Type(inner)) => integer_range(inner),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `0` as `0.0` on a field that holds an `f64`, so that a bound or a default is written as
/// for any number.
pub(crate) fn float_if(lit: Lit, float: bool) -> Lit {
    match lit {
        Lit::Int(int) if float && int.suffix().is_empty() => Lit::Float(syn::LitFloat::new(
            &format!("{}.0", int.base10_digits()),
            int.span(),
        )),
        lit => lit,
    }
}

/// A `refuse(ends_with("@gmail.com"), message = "…")` rule.
pub(crate) struct Refusal {
    pub(crate) ident: Ident,
    pub(crate) by: Match,
    pub(crate) values: Vec<LitStr>,
    pub(crate) message: LitStr,
}

impl Refusal {
    fn by_tokens(&self, private: &TokenStream) -> TokenStream {
        let name = match self.by {
            Match::Equals => "Equals",
            Match::StartsWith => "StartsWith",
            Match::EndsWith => "EndsWith",
            Match::Contains => "Contains",
        };
        let name = format_ident!("{name}");
        quote!(#private::Match::#name)
    }

    /// Whether `text` is one the rule refuses.
    pub(crate) fn matches(&self, text: &str) -> bool {
        let values: Vec<String> = self.values.iter().map(LitStr::value).collect();
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        self.by.matches(text, &values)
    }
}

/// The rules declared on one field, each with the span of its attribute.
#[derive(Default)]
pub(crate) struct FieldRules {
    min: Option<(Ident, Lit)>,
    max: Option<(Ident, Lit)>,
    length: Option<(Ident, Option<LitInt>, Option<LitInt>)>,
    email: Option<Ident>,
    url: Option<Ident>,
    pub(crate) refuse: Vec<Refusal>,
    one_of: Option<(Ident, Vec<LitStr>)>,
    default: Option<Expr>,
    fake: Option<(Ident, Expr)>,
    secret: bool,
    rename: Option<(Ident, LitStr)>,
    max_size: Option<(Ident, LitStr)>,
    types: Option<(Ident, Vec<LitStr>)>,
    max_count: Option<(Ident, LitInt)>,
}

impl FieldRules {
    fn parse(field: &syn::Field) -> syn::Result<FieldRules> {
        let mut rules = FieldRules::default();
        let float = is_float(&field.ty);
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("input")) {
            attr.parse_nested_meta(|meta| {
                let Some(ident) = meta.path.get_ident().cloned() else {
                    return Err(unknown(&meta, "Input", FIELD_ATTRIBUTES));
                };
                if rules.rule(&meta, &ident, float, "Input")? {
                    return Ok(());
                }
                let twice = || {
                    invalid(
                        ident.span(),
                        "Input",
                        &format!("`{ident}` is declared twice"),
                    )
                };
                match ident.to_string().as_str() {
                    "one_of" => {
                        let content;
                        syn::parenthesized!(content in meta.input);
                        let values: Vec<LitStr> = content
                            .parse_terminated(|input| input.parse::<LitStr>(), syn::Token![,])?
                            .into_iter()
                            .collect();
                        if values.is_empty() {
                            return Err(invalid(
                                ident.span(),
                                "Input",
                                "`one_of` needs at least one value: `one_of(\"a\", \"b\")`",
                            ));
                        }
                        if rules.one_of.replace((ident.clone(), values)).is_some() {
                            return Err(twice());
                        }
                    }
                    "secret" => rules.secret = true,
                    "rename" => {
                        let wire: LitStr = meta.value()?.parse()?;
                        if wire.value().is_empty() {
                            return Err(invalid(
                                wire.span(),
                                "Input",
                                "`rename` needs a non-empty name: `rename = \"banId\"`",
                            ));
                        }
                        if rules.rename.replace((ident.clone(), wire)).is_some() {
                            return Err(twice());
                        }
                    }
                    "max_size" => {
                        let size: LitStr = meta.value()?.parse()?;
                        if rules.max_size.replace((ident.clone(), size)).is_some() {
                            return Err(twice());
                        }
                    }
                    "max_count" => {
                        let count: LitInt = meta.value()?.parse()?;
                        if rules.max_count.replace((ident.clone(), count)).is_some() {
                            return Err(twice());
                        }
                    }
                    "types" => {
                        let content;
                        syn::parenthesized!(content in meta.input);
                        let values: Vec<LitStr> = content
                            .parse_terminated(|input| input.parse::<LitStr>(), syn::Token![,])?
                            .into_iter()
                            .collect();
                        if rules.types.replace((ident.clone(), values)).is_some() {
                            return Err(twice());
                        }
                    }
                    "default" => {
                        let value = match meta.value()?.parse()? {
                            Expr::Lit(mut lit) => {
                                lit.lit = float_if(lit.lit, float);
                                Expr::Lit(lit)
                            }
                            value => value,
                        };
                        if rules.default.replace(value).is_some() {
                            return Err(twice());
                        }
                    }
                    "fake" => {
                        let value = match meta.value()?.parse()? {
                            Expr::Lit(mut lit) => {
                                lit.lit = float_if(lit.lit, float);
                                Expr::Lit(lit)
                            }
                            value => value,
                        };
                        if rules.fake.replace((ident.clone(), value)).is_some() {
                            return Err(twice());
                        }
                    }
                    _ => return Err(unknown(&meta, "Input", FIELD_ATTRIBUTES)),
                }
                Ok(())
            })?;
        }
        rules.met(rules.default.as_ref(), field)?;
        // A `fake` written as a text is compared with the field's `refuse` rules here; another
        // expression is checked when `fake()` runs.
        if let Some((
            _,
            Expr::Lit(syn::ExprLit {
                lit: Lit::Str(text),
                ..
            }),
        )) = &rules.fake
            && rules.refuse.iter().any(|r| r.matches(&text.value()))
        {
            let field_name = field
                .ident
                .as_ref()
                .map(|i| i.unraw().to_string())
                .unwrap_or_default();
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
        Ok(rules)
    }

    /// `CMP0046` when no value meets the rules, or when the default does not: what the
    /// declaration says alone, checked before any value is read.
    pub(crate) fn met(&self, default: Option<&Expr>, field: &syn::Field) -> syn::Result<()> {
        let name = field
            .ident
            .as_ref()
            .map(|i| i.unraw().to_string())
            .unwrap_or_default();
        let refuse = |span: Span, reason: String| {
            Err(error(
                span,
                CMP0046,
                &[("field", &name), ("reason", &reason)],
                &[],
            ))
        };
        let number = |lit: &Lit| match lit {
            Lit::Int(int) => int.base10_parse::<f64>().ok(),
            Lit::Float(float) => float.base10_parse::<f64>().ok(),
            _ => None,
        };
        // Whole numbers are compared as integers: `f64` is not exact above 2^53.
        let whole = |lit: &Lit| match lit {
            Lit::Int(int) => int.base10_parse::<i128>().ok(),
            _ => None,
        };
        let above = |a: &Lit, b: &Lit| match (whole(a), whole(b)) {
            (Some(a), Some(b)) => a > b,
            _ => number(a).zip(number(b)).is_some_and(|(a, b)| a > b),
        };
        let digits = |lit: &Lit| match lit {
            Lit::Int(int) => int.base10_digits().to_string(),
            Lit::Float(float) => float.base10_digits().to_string(),
            _ => String::new(),
        };
        // A bound the field's type cannot hold: the range is checked before the bounds are
        // compared with each other, so `min = 300, max = 5` on a `u8` reports the range.
        if let Some((name_ty, low, high)) = integer_range(&field.ty) {
            for (ident, lit) in self.min.iter().chain(self.max.iter()) {
                let reason = match lit {
                    Lit::Float(_) => Some(format!(
                        "is written with a decimal point, and `{name_ty}` holds whole numbers only"
                    )),
                    Lit::Int(int) => match int.base10_parse::<i128>() {
                        Ok(n) if (low..=high).contains(&n) => None,
                        _ => Some(format!(
                            "is outside the range of `{name_ty}` ({low} to {high})"
                        )),
                    },
                    _ => None,
                };
                if let Some(reason) = reason {
                    return Err(error(
                        ident.span(),
                        CMP0063,
                        &[
                            ("field", &name),
                            ("rule", &ident.to_string()),
                            ("bound", &digits(lit)),
                            ("reason", &reason),
                        ],
                        &[],
                    ));
                }
            }
        }
        if let (Some((_, lo)), Some((ident, hi))) = (&self.min, &self.max)
            && above(lo, hi)
        {
            return refuse(
                ident.span(),
                format!("`min = {}` is above `max = {}`", digits(lo), digits(hi)),
            );
        }
        let bound = |b: &Option<LitInt>| b.as_ref().and_then(|b| b.base10_parse::<usize>().ok());
        if let Some((ident, low, high)) = &self.length
            && let (Some(low), Some(high)) = (bound(low), bound(high))
            && low > high
        {
            return refuse(
                ident.span(),
                format!("`length(min = {low}, max = {high})` has its minimum above its maximum"),
            );
        }
        if let Some((_, values)) = &self.one_of {
            for value in values {
                if self.refuse.iter().any(|r| r.matches(&value.value())) {
                    return refuse(
                        value.span(),
                        format!(
                            "`one_of` allows {:?}, which a `refuse` rule matches: the factory could draw it",
                            value.value()
                        ),
                    );
                }
            }
        }
        let Some(Expr::Lit(default)) = default else {
            return Ok(());
        };
        match &default.lit {
            lit @ (Lit::Int(_) | Lit::Float(_)) => {
                if let Some((_, min)) = &self.min
                    && above(min, lit)
                {
                    return refuse(
                        default.span(),
                        format!(
                            "its default, {}, is below `min = {}`",
                            digits(lit),
                            digits(min)
                        ),
                    );
                }
                if let Some((_, max)) = &self.max
                    && above(lit, max)
                {
                    return refuse(
                        default.span(),
                        format!(
                            "its default, {}, is above `max = {}`",
                            digits(lit),
                            digits(max)
                        ),
                    );
                }
            }
            Lit::Str(text) => {
                if self.refuse.iter().any(|r| r.matches(&text.value())) {
                    return refuse(
                        default.span(),
                        "its default is refused by a `refuse` rule".to_string(),
                    );
                }
                let length = text.value().chars().count();
                if let Some((_, low, high)) = &self.length {
                    let fits = bound(low).is_none_or(|low| length >= low)
                        && bound(high).is_none_or(|high| length <= high);
                    if !fits {
                        return refuse(
                            default.span(),
                            format!("its default has {length} characters, outside its `length`"),
                        );
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A rule shared by models and inputs, parsed into `self`: whether `ident` is one.
    pub(crate) fn rule(
        &mut self,
        meta: &ParseNestedMeta,
        ident: &Ident,
        float: bool,
        derive: &str,
    ) -> syn::Result<bool> {
        let rules = self;
        let twice = || {
            invalid(
                ident.span(),
                derive,
                &format!("`{ident}` is declared twice"),
            )
        };
        match ident.to_string().as_str() {
            "min" | "max" => {
                let bound = float_if(meta.value()?.parse()?, float);
                let slot = if ident == "min" {
                    &mut rules.min
                } else {
                    &mut rules.max
                };
                if slot.replace((ident.clone(), bound)).is_some() {
                    return Err(twice());
                }
            }
            name @ ("length" | "password_length") if name == "length" || derive == "Model" => {
                let (mut min, mut max) = (None, None);
                meta.parse_nested_meta(|bound| {
                    if bound.path.is_ident("min") {
                        min = Some(bound.value()?.parse::<LitInt>()?);
                    } else if bound.path.is_ident("max") {
                        max = Some(bound.value()?.parse::<LitInt>()?);
                    } else {
                        return Err(invalid(
                            bound.path.span(),
                            derive,
                            &format!("`{ident}` takes `min = …` and `max = …`"),
                        ));
                    }
                    Ok(())
                })?;
                if min.is_none() && max.is_none() {
                    return Err(invalid(
                        ident.span(),
                        derive,
                        &format!("`{ident}` needs `min = …`, `max = …` or both"),
                    ));
                }
                if rules.length.replace((ident.clone(), min, max)).is_some() {
                    return Err(twice());
                }
            }
            "refuse" => {
                let (mut by, mut message) = (None, None);
                meta.parse_nested_meta(|inner| {
                    if inner.path.is_ident("message") {
                        if message.replace(inner.value()?.parse::<LitStr>()?).is_some() {
                            return Err(invalid(inner.path.span(), derive, "`message` is declared twice"));
                        }
                        return Ok(());
                    }
                    let matcher = inner.path.get_ident().map(|i| i.to_string());
                    let Some(kind) = matcher.as_deref().and_then(Match::from_name) else {
                        return Err(invalid(
                            inner.path.span(),
                            derive,
                            "`refuse` takes one of `equals(…)`, `starts_with(…)`, `ends_with(…)` or `contains(…)`, and `message = \"…\"`",
                        ));
                    };
                    let content;
                    syn::parenthesized!(content in inner.input);
                    let values: Vec<LitStr> = content
                        .parse_terminated(|input| input.parse::<LitStr>(), syn::Token![,])?
                        .into_iter()
                        .collect();
                    if let Some(value) = values.iter().find(|v| !v.value().is_ascii()) {
                        return Err(invalid(
                            value.span(),
                            derive,
                            "`refuse` compares ignoring ASCII case, so its values must be ASCII: PostgreSQL's `lower()` would fold a letter such as `É` where the input does not",
                        ));
                    }
                    if values.is_empty() || values.iter().any(|v| v.value().is_empty()) {
                        return Err(invalid(
                            inner.path.span(),
                            derive,
                            &format!("`{}` needs at least one text, none empty: `{}(\"@gmail.com\")`", kind.name(), kind.name()),
                        ));
                    }
                    if by.replace((kind, values)).is_some() {
                        return Err(invalid(
                            inner.path.span(),
                            derive,
                            "`refuse` takes one matcher: declare a second `refuse(…)` for another",
                        ));
                    }
                    Ok(())
                })?;
                let Some((by, values)) = by else {
                    return Err(invalid(
                        ident.span(),
                        derive,
                        "`refuse` needs a matcher: `refuse(ends_with(\"@gmail.com\"), message = \"must be a work address\")`",
                    ));
                };
                let Some(message) = message.filter(|m| !m.value().is_empty()) else {
                    return Err(invalid(
                        ident.span(),
                        derive,
                        "`refuse` needs its `message = \"…\"`, which continues the field's name: `must be a work address`",
                    ));
                };
                rules.refuse.push(Refusal {
                    ident: ident.clone(),
                    by,
                    values,
                    message,
                });
            }
            "email" | "url" => {
                let slot = if ident == "email" {
                    &mut rules.email
                } else {
                    &mut rules.url
                };
                if slot.replace(ident.clone()).is_some() {
                    return Err(twice());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// For a field that holds files, its `FileSpec`; `None` for other fields. Everything is
    /// checked here, so that a wrong declaration never reaches the app.
    fn file(
        &self,
        field: &syn::Field,
        rust_name: &str,
        wire_name: &str,
    ) -> syn::Result<Option<TokenStream>> {
        let declared = self.max_size.is_some() || self.types.is_some() || self.max_count.is_some();
        let shape = file_shape(&field.ty);
        let invalid = |span: Span, reason: &str| {
            error(
                span,
                CMP0017,
                &[("field", rust_name), ("reason", reason)],
                &[],
            )
        };
        if !declared {
            return match shape {
                Some(_) => Err(invalid(
                    field.ty.span(),
                    "a file field declares its `max_size` and `types`",
                )),
                None => Ok(None),
            };
        }
        let Some(shape) = shape else {
            return Err(invalid(
                field.ty.span(),
                "`max_size`, `types` and `max_count` go on a field of type `File`, `Option<File>` or `Vec<File>`",
            ));
        };
        let Some((_, size)) = &self.max_size else {
            return Err(invalid(
                field.ty.span(),
                "it needs `max_size = \"…\"`, such as `\"5MB\"`",
            ));
        };
        let max_size = balise_core::text::parse_size(&size.value())
            .filter(|size| *size > 0)
            .ok_or_else(|| {
                invalid(
                    size.span(),
                    "`max_size` is a size such as `\"512KB\"`, `\"5MB\"` or `\"2GB\"`",
                )
            })? as u64;
        let Some((types_ident, types)) = &self.types else {
            return Err(invalid(
                field.ty.span(),
                "it needs `types(…)`, such as `types(\"image/png\", \"image/jpeg\")`",
            ));
        };
        if types.is_empty() {
            return Err(invalid(
                types_ident.span(),
                "`types(…)` lists at least one type",
            ));
        }
        for mime in types {
            if !balise_core::file::is_known(&mime.value()) {
                let known = balise_core::file::known_types().join(", ");
                let reason = format!(
                    "Balise cannot recognize `{}` by its content; supported types: {known}",
                    mime.value()
                );
                return Err(invalid(mime.span(), &reason));
            }
        }
        let max_count: u32 = match (shape, &self.max_count) {
            (FileShape::Many, Some((_, count))) => match count.base10_parse::<u32>() {
                Ok(count) if count > 0 => count,
                _ => {
                    return Err(invalid(
                        count.span(),
                        "`max_count` is a whole number from 1",
                    ));
                }
            },
            (FileShape::Many, None) => {
                return Err(invalid(
                    field.ty.span(),
                    "a `Vec<File>` declares how many files it takes: `max_count = 4`",
                ));
            }
            (FileShape::One, Some((ident, _))) => {
                return Err(invalid(
                    ident.span(),
                    "`max_count` goes on a `Vec<File>`; a `File` takes one file",
                ));
            }
            (FileShape::One, None) => 1,
        };
        let rules = [
            self.min.as_ref().map(|(i, _)| i),
            self.max.as_ref().map(|(i, _)| i),
            self.email.as_ref(),
            self.url.as_ref(),
            self.refuse.first().map(|r| &r.ident),
            self.one_of.as_ref().map(|(i, _)| i),
            self.fake.as_ref().map(|(i, _)| i),
        ];
        if let Some(ident) = rules.into_iter().flatten().next() {
            let reason = format!("`{ident}` does not apply to files");
            return Err(invalid(ident.span(), &reason));
        }
        if let Some(default) = &self.default {
            return Err(invalid(
                default.span(),
                "a file field has no default; use `Option<File>`",
            ));
        }
        let private = quote!(::balise::__private);
        Ok(Some(quote! {
            #private::FileSpec {
                field: #wire_name,
                max_size: #max_size,
                types: &[#(#types),*],
                max_count: #max_count,
            }
        }))
    }

    /// The rules shared with models, as data: `&[Rule::Min { … }, …]`.
    pub(crate) fn data(&self, private: &TokenStream) -> TokenStream {
        let rule = quote!(#private::Rule);
        let mut data = Vec::new();
        let bound = |lit: &Lit| {
            // As written, `_` included: the text goes into the `CHECK` of the column, which a
            // frozen migration holds, and PostgreSQL 16 and later read the separators.
            let shown = quote!(#lit).to_string();
            // An integer goes through `i128`: a bare literal in `as f64` would be an `i32`.
            let value = match lit {
                Lit::Int(int) if int.suffix().is_empty() => quote!((#lit as i128) as f64),
                _ => quote!(#lit as f64),
            };
            quote!({ value: #value, shown: #shown })
        };
        if let Some((_, lit)) = &self.min {
            let bound = bound(lit);
            data.push(quote!(#rule::Min #bound));
        }
        if let Some((_, lit)) = &self.max {
            let bound = bound(lit);
            data.push(quote!(#rule::Max #bound));
        }
        if let Some((_, min, max)) = &self.length {
            let bound = |b: &Option<LitInt>| match b {
                Some(b) => quote!(::core::option::Option::Some(#b)),
                None => quote!(::core::option::Option::None),
            };
            let (min, max) = (bound(min), bound(max));
            data.push(quote!(#rule::Length { min: #min, max: #max }));
        }
        if self.email.is_some() {
            data.push(quote!(#rule::Email));
        }
        if self.url.is_some() {
            data.push(quote!(#rule::Url));
        }
        for refusal in &self.refuse {
            let by = refusal.by_tokens(private);
            let (values, message) = (&refusal.values, &refusal.message);
            data.push(
                quote!(#rule::Refuse { by: #by, values: &[#(#values),*], message: #message }),
            );
        }
        quote!(&[#(#data),*])
    }

    /// The field as its description gives it: its type, what it is when absent, its rules.
    fn described(
        &self,
        private: &TokenStream,
        ty: &syn::Type,
        wire_name: &str,
        rust_name: &str,
        model: Option<&syn::Path>,
        file: &Option<TokenStream>,
    ) -> TokenStream {
        let describe = quote!(#private::describe);
        let rules = self.data(private);
        let inherited = match model.filter(|_| file.is_none()) {
            Some(path) => {
                quote!(#private::inherited(<#path as #private::ModelRules>::RULES, #rust_name))
            }
            None => quote!(&[]),
        };
        let one_of = self
            .one_of
            .as_ref()
            .map(|(_, values)| values.clone())
            .unwrap_or_default();
        let secret = self.secret;
        let (absent, default) = match &self.default {
            Some(default) => {
                let text = match default {
                    Expr::Lit(syn::ExprLit {
                        lit: Lit::Str(text),
                        ..
                    }) => text.value(),
                    other => quote!(#other).to_string().replace(" :: ", "::"),
                };
                (
                    quote!(#describe::Absent::Default),
                    quote!(::core::option::Option::Some(#text)),
                )
            }
            None => (quote!(absent), quote!(::core::option::Option::None)),
        };
        let file = match file {
            Some(spec) => quote!(::core::option::Option::Some(#spec)),
            None => quote!(::core::option::Option::None),
        };
        quote! {{
            #[allow(unused_variables)]
            let (ty, absent) = (&#describe::Probe::<#ty>::new()).input(types);
            #describe::InputField {
                name: #wire_name,
                ty,
                absent: #absent,
                default: #default,
                rules: #rules,
                inherited: #inherited,
                one_of: &[#(#one_of),*],
                secret: #secret,
                file: #file,
            }
        }}
    }

    /// Whether a rule shared with models is declared.
    pub(crate) fn any(&self) -> bool {
        self.min.is_some()
            || self.max.is_some()
            || self.length.is_some()
            || self.email.is_some()
            || self.url.is_some()
            || !self.refuse.is_empty()
    }

    /// One call per rule, each spanned on its attribute so that a rule on the wrong type
    /// points at the rule.
    pub(crate) fn checks(&self, private: &TokenStream) -> Vec<TokenStream> {
        let mut checks = Vec::new();
        let rules = quote!(#private::rules);
        if let Some((ident, bound)) = &self.min {
            checks.push(quote_spanned!(ident.span()=> #rules::min(__balise_value, #bound)));
        }
        if let Some((ident, bound)) = &self.max {
            checks.push(quote_spanned!(ident.span()=> #rules::max(__balise_value, #bound)));
        }
        if let Some((ident, min, max)) = &self.length {
            let bound = |b: &Option<LitInt>| match b {
                Some(b) => quote!(::core::option::Option::Some(#b)),
                None => quote!(::core::option::Option::None),
            };
            let (min, max) = (bound(min), bound(max));
            checks.push(quote_spanned!(ident.span()=> #rules::length(__balise_value, #min, #max)));
        }
        if let Some(ident) = &self.email {
            checks.push(quote_spanned!(ident.span()=> #rules::email(__balise_value)));
        }
        if let Some(ident) = &self.url {
            checks.push(quote_spanned!(ident.span()=> #rules::url(__balise_value)));
        }
        for refusal in &self.refuse {
            let by = refusal.by_tokens(private);
            let (values, message) = (&refusal.values, &refusal.message);
            checks.push(quote_spanned!(refusal.ident.span()=>
                #rules::refuse(__balise_value, #by, &[#(#values),*], #message)
            ));
        }
        if let Some((ident, values)) = &self.one_of {
            checks.push(
                quote_spanned!(ident.span()=> #rules::one_of(__balise_value, &[#(#values),*])),
            );
        }
        checks
    }
}

/// How many files a field type holds, read from its syntax.
#[derive(Clone, Copy)]
enum FileShape {
    /// `File` or `Option<File>`.
    One,
    /// `Vec<File>`.
    Many,
}

fn file_shape(ty: &syn::Type) -> Option<FileShape> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident == "File" {
        return Some(FileShape::One);
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    let Some(syn::GenericArgument::Type(inner)) = args.args.first() else {
        return None;
    };
    match (segment.ident.to_string().as_str(), file_shape(inner)) {
        ("Option", Some(FileShape::One)) => Some(FileShape::One),
        ("Vec", Some(FileShape::One)) => Some(FileShape::Many),
        _ => None,
    }
}
