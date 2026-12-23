//! `#[derive(CommandArgs)]`: the arguments of a command of the app's binary.

use balise_core::error_codes::CMP0069;
use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, PathArguments, Type};

use crate::command::doc;
use crate::error;

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(invalid(
            input.generics.span(),
            "it has generics or lifetimes: remove them, a field holds its own value (`String`, not `&str`)",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(invalid(
            name.span(),
            "it is not a struct: derive it on a struct with named fields, or on a unit struct",
        ));
    };
    let named = match &data.fields {
        Fields::Named(named) => named.named.iter().collect::<Vec<_>>(),
        Fields::Unit => Vec::new(),
        Fields::Unnamed(fields) => {
            return Err(invalid(
                fields.span(),
                "its fields have no names: name each one, `file: String`",
            ));
        }
    };
    let private = quote!(::balise::__private);
    let mut declared = Vec::new();
    let mut reads = Vec::new();
    for field in &named {
        let ident = field.ident.as_ref().expect("a named field");
        let text = ident.to_string();
        let text = text.trim_start_matches("r#").replace('_', "-");
        if text == "help" {
            return Err(invalid(
                ident.span(),
                "a field is named `help`, which `--help` already is: rename it",
            ));
        }
        let help = doc(&field.attrs).replace('\n', " ");
        let ty = &field.ty;
        let value_name = |inner: &Type| quote_spanned! { inner.span() => <#inner as #private::CommandValue>::value_name() };
        let (arg, read) = if is(ty, "bool") {
            (
                quote!(#private::Arg::flag(#text, #help)),
                quote!(__args.flag(#text)),
            )
        } else if let Some(inner) = argument_of(ty, "Option") {
            if is(inner, "bool") {
                return Err(invalid(
                    ty.span(),
                    "a field is an `Option<bool>`: a `bool` flag is already given or not, remove the `Option`",
                ));
            }
            let value_name = value_name(inner);
            (
                quote!(#private::Arg::option(#text, #value_name, #help)),
                quote_spanned!(inner.span() => __args.take_optional::<#inner>(#text)?),
            )
        } else if let Some(inner) = argument_of(ty, "Vec") {
            let value_name = value_name(inner);
            (
                quote!(#private::Arg::option(#text, #value_name, #help).repeated()),
                quote_spanned!(inner.span() => __args.take_all::<#inner>(#text)?),
            )
        } else {
            (
                quote!(#private::Arg::required(#text, #help)),
                quote_spanned!(ty.span() => __args.take::<#ty>(#text)?),
            )
        };
        declared.push(arg);
        reads.push(quote!(#ident: #read));
    }
    let built = match &data.fields {
        Fields::Unit => quote!(#name),
        _ => quote!(#name { #(#reads),* }),
    };
    Ok(quote! {
        impl #private::CommandArgs for #name {
            fn args() -> ::std::vec::Vec<#private::Arg> {
                ::std::vec![#(#declared),*]
            }

            fn from_args(
                __args: &#private::Args,
            ) -> ::core::result::Result<Self, ::std::string::String> {
                let _ = __args;
                ::core::result::Result::Ok(#built)
            }
        }
    })
}

fn is(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == name))
}

/// `T` of `Option<T>` or `Vec<T>`.
fn argument_of<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    if segment.ident != wrapper {
        return None;
    }
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    match arguments.args.first()? {
        GenericArgument::Type(inner) => Some(inner),
        _ => None,
    }
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0069, &[("reason", reason)], &[])
}
