//! `#[balise::command]`: a command of the app's binary.

use balise_core::command::RESERVED;
use balise_core::error_codes::{CMP0068, CMP0070};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Attribute, Expr, FnArg, ItemFn, Lit, Meta, ReturnType};

use crate::error;

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(invalid(
            attr.span(),
            "the attribute is given arguments: write `#[balise::command]` alone",
        ));
    }
    let function: ItemFn = syn::parse2(item.clone()).map_err(|_| {
        invalid(
            item.span(),
            "it is not on a function: put it on an `async fn`",
        )
    })?;
    if function.sig.asyncness.is_none() {
        return Err(invalid(
            function.sig.fn_token.span(),
            "it is not an `async fn`: write `async fn import_prices(args: ImportPrices, db: Db) -> Result<()>`",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(invalid(
            function.sig.generics.span(),
            "it has generics: give each parameter a concrete type",
        ));
    }
    if matches!(function.sig.output, ReturnType::Default) {
        return Err(invalid(
            function.sig.ident.span(),
            "it returns nothing: return a `Result<()>`, so that `?` works in it",
        ));
    }
    let mut types = Vec::new();
    for input in &function.sig.inputs {
        match input {
            FnArg::Typed(typed) => types.push(typed.ty.as_ref()),
            FnArg::Receiver(receiver) => {
                return Err(invalid(
                    receiver.span(),
                    "it is a method: declare it as a function, outside the `impl`",
                ));
            }
        }
    }
    let ident = &function.sig.ident;
    let Some((arguments, services)) = types.split_first() else {
        return Err(invalid(
            ident.span(),
            "it does not take its arguments: its first parameter is a struct that derives `CommandArgs` (a unit struct when there is none), `args: ImportPrices`",
        ));
    };
    let text = ident.to_string();
    let text = text.trim_start_matches("r#");
    let name = text.replace('_', "-");
    if RESERVED.contains(&name.as_str()) {
        return Err(error(
            ident.span(),
            CMP0070,
            &[("name", &name)],
            &[("name", &name)],
        ));
    }
    let about = doc(&function.attrs);
    if about.is_empty() {
        return Err(invalid(
            ident.span(),
            "it has no doc comment: say what it does, `/// Imports the prices of a CSV file.`",
        ));
    }
    let registration = format_ident!("__BALISE_COMMAND_{}", text.to_uppercase());
    let private = quote!(::balise::__private);
    let service_names: Vec<_> = (0..services.len())
        .map(|i| format_ident!("service{i}"))
        .collect();
    let taken = services.iter().zip(&service_names).map(|(service, name)| {
        quote_spanned! { service.span() =>
            let #name = #private::from_command::<#service>().await?;
        }
    });
    let args = quote_spanned! { arguments.span() => <#arguments as #private::CommandArgs> };
    Ok(quote! {
        #function

        #private::__register_command!(#registration, #private::Command {
            name: #name,
            about: #about,
            args: #args::args,
            run: |__args| {
                let __parsed = #args::from_args(__args)?;
                ::core::result::Result::Ok(::std::boxed::Box::pin(async move {
                    #(#taken)*
                    #ident(__parsed #(, #service_names)*).await
                }))
            },
            file: ::core::file!(),
            line: ::core::line!(),
        });
    })
}

/// The text of the doc comments, its lines as written.
pub(crate) fn doc(attrs: &[Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter_map(|attr| match &attr.meta {
            Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
                Expr::Lit(literal) => match &literal.lit {
                    Lit::Str(text) => {
                        let text = text.value();
                        Some(text.strip_prefix(' ').unwrap_or(&text).to_string())
                    }
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect();
    lines.join("\n").trim().to_string()
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0068, &[("reason", reason)], &[])
}
