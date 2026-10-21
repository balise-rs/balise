//! `#[balise::test]`: an `async` test, with a database of its own when it takes `db: Db`, and
//! `#[balise::seed]`: a dataset of the dev database.

use balise_core::error_codes::{CMP0043, CMP0044};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{FnArg, ItemFn};

use crate::error;

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(invalid(attr.span(), "the attribute takes no arguments"));
    }
    let function: ItemFn =
        syn::parse2(item.clone()).map_err(|_| invalid(item.span(), "it goes on an `async fn`"))?;
    let sig = &function.sig;
    if sig.asyncness.is_none() {
        return Err(invalid(
            sig.fn_token.span(),
            "a test is an `async fn`: `async fn creates_an_order(db: Db) -> Result<()>`",
        ));
    }
    if !sig.generics.params.is_empty() {
        return Err(invalid(sig.generics.span(), "it cannot have generics"));
    }
    let with_db = match sig.inputs.len() {
        0 => false,
        1 if matches!(&sig.inputs[0], FnArg::Typed(_)) => true,
        _ => {
            return Err(invalid(
                sig.inputs.span(),
                "it takes nothing, or `db: Db` for a database of its own",
            ));
        }
    };
    let name = &sig.ident;
    let attrs = &function.attrs;
    let body = format_ident!("__balise_test");
    let mut inner = function.clone();
    inner.attrs.clear();
    inner.vis = syn::Visibility::Inherited;
    inner.sig.ident = body.clone();
    let missing = CMP0043.report(&[], &[]);
    let test_name = quote!(::core::concat!(
        ::core::module_path!(),
        "::",
        ::core::stringify!(#name)
    ));
    let run = match with_db {
        true => {
            let files = crate::run::files()?;
            quote!(::balise::__private::run_test!(#missing; #files, #test_name, #body))
        }
        false => quote!(::balise::__private::run_test!(#missing; #test_name, #body)),
    };
    Ok(quote! {
        #[::core::prelude::v1::test]
        #(#attrs)*
        fn #name() {
            #inner
            #run
        }
    })
}

/// `#[balise::seed]`: registers the function as the dataset of its name.
pub(crate) fn seed(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    if !attr.is_empty() {
        return Err(invalid_seed(
            attr.span(),
            "the attribute takes no arguments",
        ));
    }
    let function: ItemFn = syn::parse2(item.clone())
        .map_err(|_| invalid_seed(item.span(), "it goes on an `async fn`"))?;
    if function.sig.asyncness.is_none() {
        return Err(invalid_seed(
            function.sig.fn_token.span(),
            "a dataset is an `async fn`: `async fn dev(db: Db) -> Result<()>`",
        ));
    }
    if !function.sig.generics.params.is_empty() {
        return Err(invalid_seed(
            function.sig.generics.span(),
            "it cannot have generics",
        ));
    }
    let name = &function.sig.ident;
    let name_text = name.to_string();
    let registration = format_ident!("__BALISE_SEED_{}", name_text.to_uppercase());
    let private = quote!(::balise::__private);
    Ok(quote! {
        #function

        #private::__register_seed!(#registration, #private::Seed {
            name: #name_text,
            run: || #private::task_future(#name),
            file: ::core::file!(),
            line: ::core::line!(),
        });
    })
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0044, &[("what", "test"), ("reason", reason)], &[])
}

fn invalid_seed(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0044, &[("what", "seed"), ("reason", reason)], &[])
}
