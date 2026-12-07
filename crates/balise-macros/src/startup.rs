//! `#[balise::startup]`: a function the app runs when it starts.

use balise_core::error_codes::CMP0059;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{ItemFn, ReturnType};

use crate::error;

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(invalid(attr.span(), "the attribute takes no arguments"));
    }
    let function: ItemFn =
        syn::parse2(item.clone()).map_err(|_| invalid(item.span(), "it goes on an `async fn`"))?;
    if function.sig.asyncness.is_none() {
        return Err(invalid(
            function.sig.fn_token.span(),
            "it must be an `async fn`: `async fn resume(db: Db) -> Result<()>`",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(invalid(
            function.sig.generics.span(),
            "it cannot have generics",
        ));
    }
    if matches!(function.sig.output, ReturnType::Default) {
        return Err(invalid(
            function.sig.ident.span(),
            "it must return a `Result<()>`, so that `?` works in it",
        ));
    }
    let name = &function.sig.ident;
    let name_text = name.to_string();
    let registration = format_ident!("__BALISE_STARTUP_{}", name_text.to_uppercase());
    let private = quote!(::balise::__private);
    Ok(quote! {
        #function

        #private::__register_startup!(#registration, #private::Startup {
            name: ::core::concat!(::core::module_path!(), "::", #name_text),
            run: || #private::task_future(#name),
            file: ::core::file!(),
            line: ::core::line!(),
        });
    })
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0059, &[("reason", reason)], &[])
}
