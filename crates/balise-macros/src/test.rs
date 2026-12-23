//! `#[balise::test]`: an `async` test, with a database of its own when it takes `db: Db`, the
//! app when it takes `app: TestApp`; and `#[balise::seed]`: a dataset of the dev database.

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
    // Each parameter by its type, as for a handler: `db: Db`, `app: TestApp`.
    let mut arguments = Vec::new();
    let mut app = false;
    for input in &sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(invalid(
                input.span(),
                "it takes `db: Db` and `app: TestApp`",
            ));
        };
        let kind = match &*typed.ty {
            syn::Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        };
        match kind.as_deref() {
            Some("Db") => arguments.push(quote!(__balise_context.db())),
            Some("TestApp") => {
                app = true;
                arguments.push(quote!(__balise_context.app()));
            }
            // What calls another service belongs to the app, which fakes it.
            _ if is_http(&typed.ty) => {
                return Err(invalid(
                    typed.ty.span(),
                    "take `app: TestApp` and pass `&app.http()` to what takes `&Http` (`app.http()` for `Http` by value)",
                ));
            }
            _ => {
                return Err(invalid(
                    typed.ty.span(),
                    "it takes `db: Db` for a database of its own, and `app: TestApp` to call the routes",
                ));
            }
        }
    }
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
    let run = match arguments.is_empty() {
        true => quote!(::balise::__private::run_test!(#missing; #test_name, #body)),
        false => {
            let files = crate::run::files()?;
            quote! {
                ::balise::__private::run_test!(
                    #missing;
                    #files,
                    #test_name,
                    #app,
                    |mut __balise_context| #body(#(#arguments),*)
                )
            }
        }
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

/// `Http` or `&Http`.
fn is_http(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::Reference(reference) => is_http(&reference.elem),
        syn::Type::Path(path) => path.path.segments.last().is_some_and(|s| s.ident == "Http"),
        _ => false,
    }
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
