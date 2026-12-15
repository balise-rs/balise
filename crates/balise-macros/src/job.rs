//! `#[balise::job]`: a function the app queues in its database and runs, again if it fails.

use std::time::Duration;

use balise_core::error_codes::CMP0060;
use balise_core::text::parse_duration;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, FnArg, ItemFn, Lit, MetaNameValue, ReturnType, Token};

use crate::error;

/// The services a job takes after its payload: as many as a task's parameters.
const MAX_SERVICES: usize = 4;

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let options = options(attr)?;
    let function: ItemFn =
        syn::parse2(item.clone()).map_err(|_| invalid(item.span(), "it goes on an `async fn`"))?;
    if function.sig.asyncness.is_none() {
        return Err(invalid(
            function.sig.fn_token.span(),
            "it must be an `async fn`: `async fn read_listing(args: ReadListing, db: Db) -> Result<()>`",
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
    let mut types = Vec::new();
    for input in &function.sig.inputs {
        match input {
            FnArg::Typed(typed) => types.push(typed.ty.as_ref()),
            FnArg::Receiver(receiver) => {
                return Err(invalid(receiver.span(), "it is a function, not a method"));
            }
        }
    }
    let Some((payload, services)) = types.split_first() else {
        return Err(invalid(
            function.sig.ident.span(),
            "its first parameter is the payload, a struct that derives `JobArgs` (a unit struct when it needs nothing): `args: ReadListing`",
        ));
    };
    if services.len() > MAX_SERVICES {
        return Err(invalid(
            function.sig.inputs.span(),
            "it takes at most four services after its payload",
        ));
    }
    let name = &function.sig.ident;
    let name_text = name.to_string();
    let registration = format_ident!("__BALISE_JOB_{}", name_text.to_uppercase());
    let private = quote!(::balise::__private);
    let service_names: Vec<_> = (0..services.len())
        .map(|i| format_ident!("service{i}"))
        .collect();
    let option = |value: Option<TokenStream>| match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    };
    let attempts = option(options.attempts.map(|n| quote!(#n)));
    let seconds = |duration: Duration| {
        let (secs, nanos) = (duration.as_secs(), duration.subsec_nanos());
        quote!(::core::time::Duration::new(#secs, #nanos))
    };
    let backoff = option(options.backoff.map(seconds));
    let timeout = option(options.timeout.map(seconds));
    Ok(quote! {
        #function

        impl #private::JobOf for #payload {
            const NAME: &'static str = ::core::concat!(::core::module_path!(), "::", #name_text);
        }

        #private::__register_job!(#registration, #private::Job {
            name: <#payload as #private::JobOf>::NAME,
            run: |json: &str| {
                let args = <#payload as #private::JobArgs>::from_json(json)?;
                ::core::result::Result::Ok(#private::task_future(
                    move |#(#service_names: #services),*| #name(args #(, #service_names)*),
                ))
            },
            attempts: #attempts,
            backoff: #backoff,
            timeout: #timeout,
            file: ::core::file!(),
            line: ::core::line!(),
        });
    })
}

/// What the attribute sets for this job; the rest comes from the `[jobs]` settings.
#[derive(Default)]
struct Options {
    attempts: Option<u32>,
    backoff: Option<Duration>,
    timeout: Option<Duration>,
}

fn options(attr: TokenStream) -> syn::Result<Options> {
    let mut options = Options::default();
    if attr.is_empty() {
        return Ok(options);
    }
    let given = syn::parse::Parser::parse2(
        Punctuated::<MetaNameValue, Token![,]>::parse_terminated,
        attr.clone(),
    )
    .map_err(|_| {
        invalid(
            attr.span(),
            "the options are written `attempts = 6, backoff = \"30s\", timeout = \"2m\"`",
        )
    })?;
    for option in given {
        let key = option.path.get_ident().map(ToString::to_string);
        let span = option.value.span();
        match key.as_deref() {
            Some("attempts") => match &option.value {
                Expr::Lit(literal) => match &literal.lit {
                    Lit::Int(number) => match number.base10_parse::<u32>() {
                        Ok(n @ 1..=100) => options.attempts = Some(n),
                        _ => return Err(invalid(span, "`attempts` is a number from 1 to 100")),
                    },
                    _ => return Err(invalid(span, "`attempts` is a number from 1 to 100")),
                },
                _ => return Err(invalid(span, "`attempts` is a number from 1 to 100")),
            },
            Some(name @ ("backoff" | "timeout")) => {
                let duration = match &option.value {
                    Expr::Lit(literal) => match &literal.lit {
                        Lit::Str(text) => parse_duration(&text.value()).filter(|d| !d.is_zero()),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(duration) = duration else {
                    return Err(invalid(
                        span,
                        &format!(
                            "`{name}` is a duration in text, such as `\"30s\"`, `\"2m\"` or `\"1h\"`"
                        ),
                    ));
                };
                match name {
                    "backoff" => options.backoff = Some(duration),
                    _ => options.timeout = Some(duration),
                }
            }
            _ => {
                return Err(invalid(
                    option.path.span(),
                    "the options are `attempts`, `backoff` and `timeout`",
                ));
            }
        }
    }
    Ok(options)
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0060, &[("reason", reason)], &[])
}
