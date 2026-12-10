//! `#[derive(Settings)]`: a struct whose fields are settings of `balise.toml`, read as a
//! parameter of a handler, a guard, a task or a startup function.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{DeriveInput, Expr, ExprLit, GenericArgument, Lit, PathArguments, Type};

use crate::input::{invalid, named_fields, unknown};

const NAME: &str = "Settings";

/// What a field's type can be, as the derive knows them.
const WHOLE: &[&str] = &[
    "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize",
];

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let fields = named_fields(&input, NAME)?;

    let mut section = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("settings")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("section") && section.is_none() {
                let text: syn::LitStr = meta.value()?.parse()?;
                section = Some(text);
                Ok(())
            } else {
                Err(unknown(&meta, NAME, "`section = \"…\"`, once"))
            }
        })?;
    }
    let Some(section) = section else {
        return Err(invalid(
            input.ident.span(),
            NAME,
            "it needs the section of `balise.toml` its keys are in: `#[settings(section = \"cron\")]`",
        ));
    };
    let section_text = section.value();
    if section_text.is_empty()
        || !section_text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(invalid(
            section.span(),
            NAME,
            "the section is written in lowercase letters, digits and `_`: `cron`, `sign_up`",
        ));
    }

    let private = quote!(::balise::__private);
    let mut statics = Vec::new();
    let mut declared = Vec::new();
    let mut builds = Vec::new();
    let mut clones = Vec::new();
    let mut debugs = Vec::new();
    for field in fields {
        let ident = field.ident.as_ref().expect("named fields");
        let text = ident.unraw().to_string();
        let key = format!("{section_text}.{text}");
        let (inner, optional) = unwrap_option(&field.ty);
        let type_name = type_name(inner).ok_or_else(|| unsupported(field.ty.span()))?;
        let known = matches!(
            type_name.as_str(),
            "String" | "Secret" | "bool" | "f64" | "Duration"
        ) || WHOLE.contains(&type_name.as_str());
        if !known {
            return Err(unsupported(field.ty.span()));
        }

        let mut default = None;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("setting")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("default") && default.is_none() {
                    let value: Expr = meta.value()?.parse()?;
                    default = Some(default_text(&value, &type_name, optional)?);
                    Ok(())
                } else {
                    Err(unknown(&meta, NAME, "`default = …`, once"))
                }
            })?;
        }
        let default_tokens = match &default {
            Some(text) => quote!(::core::option::Option::Some(#text)),
            None => quote!(::core::option::Option::None),
        };
        let doc = doc_of(&field.attrs);
        let required = !optional && default.is_none();

        let ty = inner;
        let static_name = format_ident!(
            "__BALISE_SETTING_{}_{}",
            name.to_string().to_uppercase(),
            text.to_uppercase()
        );
        statics.push(quote_spanned! {field.ty.span()=>
            #private::__register_setting!(
                #static_name,
                #private::Setting {
                    key: #key,
                    kind: #private::settings::kind(<#ty as #private::settings::SettingValue>::SECRET),
                    expected: <#ty as #private::settings::SettingValue>::EXPECTED,
                    also: &[],
                    apply: |config, raw| #private::settings::apply::<#ty>(config, raw, #key),
                    value: |config| #private::settings::value(
                        config,
                        #key,
                        #default_tokens,
                        <#ty as #private::settings::SettingValue>::SECRET,
                    ),
                }
            );
        });
        declared.push(quote_spanned! {field.ty.span()=>
            #private::settings::AppField {
                key: #key,
                doc: #doc,
                required: #required,
                secret: <#ty as #private::settings::SettingValue>::SECRET,
                default: #default_tokens,
            }
        });
        builds.push(match optional {
            true => quote!(#ident: #private::settings::optional::<#ty>(config, #key)),
            false => {
                quote!(#ident: #private::settings::field::<#ty>(config, #key, #default_tokens)?)
            }
        });
        clones.push(quote!(#ident: ::core::clone::Clone::clone(&self.#ident)));
        debugs.push(quote!(.field(#text, &self.#ident)));
    }

    let name_text = name.to_string();
    let build = format_ident!("__balise_build_{}", name_text.to_lowercase());
    let fields_name = format_ident!("__BALISE_FIELDS_{}", name_text.to_uppercase());
    let registration = format_ident!("__BALISE_SETTINGS_{}", name_text.to_uppercase());

    Ok(quote! {
        impl ::core::clone::Clone for #name {
            fn clone(&self) -> #name {
                #name { #(#clones),* }
            }
        }

        impl ::core::fmt::Debug for #name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_struct(#name_text) #(#debugs)* .finish()
            }
        }

        impl #private::FromRequest for #name {
            fn from_request(
                _: &mut #private::Request,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<Self, #private::Error>,
            > + ::core::marker::Send {
                #private::settings::get::<#name>()
            }
        }

        impl #private::FromTask for #name {
            fn from_task() -> impl ::core::future::Future<
                Output = ::core::result::Result<Self, #private::Error>,
            > + ::core::marker::Send {
                #private::settings::get::<#name>()
            }
        }

        #[doc(hidden)]
        fn #build(
            config: &#private::Config,
        ) -> ::core::result::Result<#private::StateValue, #private::settings::Missing> {
            ::core::result::Result::Ok(#private::erase(#name { #(#builds),* }))
        }

        #[doc(hidden)]
        static #fields_name: &[#private::settings::AppField] = &[#(#declared),*];

        #(#statics)*

        #private::__register_app_settings!(
            #registration,
            #private::settings::AppSettings {
                name: #name_text,
                section: #section_text,
                file: ::core::file!(),
                line: ::core::line!(),
                type_id: ::core::any::TypeId::of::<#name>,
                fields: #fields_name,
                build: #build,
            }
        );
    })
}

fn unsupported(span: proc_macro2::Span) -> syn::Error {
    invalid(
        span,
        NAME,
        "a field is a `String`, a `Secret`, a `bool`, a whole number, an `f64` or a `Duration`, or an `Option` of one of them",
    )
}

/// `Option<T>` as `T`, and whether it was one.
fn unwrap_option(ty: &Type) -> (&Type, bool) {
    if let Type::Path(path) = ty
        && let Some(last) = path.path.segments.last()
        && last.ident == "Option"
        && let PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(GenericArgument::Type(inner)) = args.args.first()
    {
        return (inner, true);
    }
    (ty, false)
}

fn type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

/// A default as `balise.toml` writes it, checked for the type of its field.
fn default_text(value: &Expr, type_name: &str, optional: bool) -> syn::Result<String> {
    let wrong = |reason: &str| invalid(value.span(), NAME, reason);
    if optional {
        return Err(wrong(
            "an `Option` field is not set when nothing gives it a value: it has no default",
        ));
    }
    if type_name == "Secret" {
        return Err(wrong(
            "a `Secret` has no default: it is given by the deploy, never written in the code",
        ));
    }
    let Expr::Lit(ExprLit { lit, .. }) = value else {
        return Err(wrong(
            "a default is a literal: `default = \"30s\"`, `default = true`, `default = 20`",
        ));
    };
    match (type_name, lit) {
        ("String", Lit::Str(text)) if !text.value().trim().is_empty() => Ok(text.value()),
        ("Duration", Lit::Str(text))
            if balise_core::text::parse_duration(&text.value()).is_some() =>
        {
            Ok(text.value())
        }
        ("Duration", Lit::Str(_)) => Err(wrong(
            "a duration is written as text such as `\"30s\"`, `\"2m\"` or `\"500ms\"`",
        )),
        ("bool", Lit::Bool(flag)) => Ok(flag.value().to_string()),
        ("f64", Lit::Float(n)) => Ok(n.base10_digits().to_string()),
        ("f64", Lit::Int(n)) => Ok(n.base10_digits().to_string()),
        (whole, Lit::Int(n)) if WHOLE.contains(&whole) => {
            let digits = n.base10_digits();
            let fits = match whole {
                "u8" => digits.parse::<u8>().is_ok(),
                "u16" => digits.parse::<u16>().is_ok(),
                "u32" => digits.parse::<u32>().is_ok(),
                "u64" | "usize" => digits.parse::<u64>().is_ok(),
                "i8" => digits.parse::<i8>().is_ok(),
                "i16" => digits.parse::<i16>().is_ok(),
                "i32" => digits.parse::<i32>().is_ok(),
                _ => digits.parse::<i64>().is_ok(),
            };
            match fits {
                true => Ok(digits.to_string()),
                false => Err(wrong("the default does not fit the type of its field")),
            }
        }
        _ => Err(wrong(&format!(
            "the default of a `{type_name}` field is written as a {}",
            match type_name {
                "String" | "Duration" => "text: `default = \"…\"`",
                "bool" => "`true` or `false`",
                _ => "number",
            }
        ))),
    }
}

/// The doc comment of a field, on one line.
fn doc_of(attrs: &[syn::Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                Expr::Lit(ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) => Some(text.value().trim().to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    lines.join(" ").trim().to_string()
}
