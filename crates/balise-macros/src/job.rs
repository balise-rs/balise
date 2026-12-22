//! `#[balise::job]`: a function the app queues in its database and runs, again if it fails.

use std::time::Duration;

use balise_core::cron::Cron;
use balise_core::error_codes::{CMP0060, CMP0062};
use balise_core::text::{parse_duration, parse_rate};
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr, FnArg, ItemFn, Lit, Meta, ReturnType, Token};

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
    let scheduled = options.schedule.is_some();
    let (payload, services) = match (scheduled, types.split_first()) {
        // A job that runs by itself has nobody to give it a payload.
        (true, _) => (None, &types[..]),
        (false, Some((payload, services))) => (Some(*payload), services),
        (false, None) => {
            return Err(invalid(
                function.sig.ident.span(),
                "its first parameter is the payload, a struct that derives `JobArgs` (a unit struct when it needs nothing): `args: ReadListing`",
            ));
        }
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
    let schedule = option(options.schedule.as_ref().map(|text| quote!(#text)));
    let unique = options.unique;
    let concurrency = option(options.concurrency.map(|n| quote!(#n)));
    let rate = option(options.rate.map(|(count, period)| {
        let period = seconds(period);
        quote!(#private::JobRate { count: #count, period: #period })
    }));
    let (named, call, no_payload) = match payload {
        Some(payload) => (
            quote! {
                impl #private::JobOf for #payload {
                    const NAME: &'static str = ::core::concat!(::core::module_path!(), "::", #name_text);
                    const UNIQUE: bool = #unique;
                }
            },
            quote! {
                let args = <#payload as #private::JobArgs>::from_json(json)?;
                ::core::result::Result::Ok(#private::task_future(
                    move |#(#service_names: #services),*| #name(args #(, #service_names)*),
                ))
            },
            quote!(),
        ),
        None => {
            // No parameter of a scheduled job is a payload: a struct that derives `JobArgs`
            // carries a marker that this refuses.
            let checks = services.iter().map(|service| {
                quote_spanned! { service.span() =>
                    #[deny(deprecated)]
                    const _: () = {
                        trait Free {
                            const __BALISE_JOB_PAYLOAD: () = ();
                        }
                        impl<T: ?Sized> Free for T {}
                        <#service>::__BALISE_JOB_PAYLOAD
                    };
                }
            });
            (
                quote!(),
                quote! {
                    let _ = json;
                    ::core::result::Result::Ok(#private::task_future(
                        move |#(#service_names: #services),*| #name(#(#service_names),*),
                    ))
                },
                quote!(#(#checks)*),
            )
        }
    };
    let job_name = quote!(::core::concat!(::core::module_path!(), "::", #name_text));
    Ok(quote! {
        #function

        #named
        #no_payload

        #private::__register_job!(#registration, #private::Job {
            name: #job_name,
            run: |json: &str| {
                #call
            },
            attempts: #attempts,
            backoff: #backoff,
            timeout: #timeout,
            schedule: #schedule,
            unique: #unique,
            concurrency: #concurrency,
            rate: #rate,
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
    /// The cron text.
    schedule: Option<String>,
    /// Skip queueing while an equal payload (or scheduled run) is already pending.
    unique: bool,
    /// At most this many runs of this job at once across all instances.
    concurrency: Option<u32>,
    /// At most this many runs of this job per rolling period across all instances.
    rate: Option<(u32, Duration)>,
}

fn options(attr: TokenStream) -> syn::Result<Options> {
    let mut options = Options::default();
    if attr.is_empty() {
        return Ok(options);
    }
    let given = syn::parse::Parser::parse2(
        Punctuated::<Meta, Token![,]>::parse_terminated,
        attr.clone(),
    )
    .map_err(|_| {
        invalid(
            attr.span(),
            "the options are written `attempts = 6, backoff = \"30s\", timeout = \"2m\", schedule = \"0 3 * * *\", concurrency = 1, rate = \"10/m\", unique`",
        )
    })?;
    for meta in given {
        match meta {
            Meta::Path(path) => {
                if path.is_ident("unique") {
                    if options.unique {
                        return Err(invalid(path.span(), "`unique` is written once"));
                    }
                    options.unique = true;
                } else {
                    return Err(invalid(
                        path.span(),
                        "the options are `attempts`, `backoff`, `timeout`, `schedule`, `concurrency`, `rate` and `unique`",
                    ));
                }
            }
            Meta::NameValue(option) => {
                let key = option.path.get_ident().map(ToString::to_string);
                let span = option.value.span();
                match key.as_deref() {
                    Some("attempts") => match &option.value {
                        Expr::Lit(literal) => match &literal.lit {
                            Lit::Int(number) => match number.base10_parse::<u32>() {
                                Ok(n @ 1..=100) => options.attempts = Some(n),
                                _ => {
                                    return Err(invalid(
                                        span,
                                        "`attempts` is a number from 1 to 100",
                                    ));
                                }
                            },
                            _ => return Err(invalid(span, "`attempts` is a number from 1 to 100")),
                        },
                        _ => return Err(invalid(span, "`attempts` is a number from 1 to 100")),
                    },
                    Some("concurrency") => {
                        if options.concurrency.is_some() {
                            return Err(invalid(
                                option.path.span(),
                                "`concurrency` is written once",
                            ));
                        }
                        match &option.value {
                            Expr::Lit(literal) => match &literal.lit {
                                Lit::Int(number) => match number.base10_parse::<u32>() {
                                    Ok(n @ 1..=100) => options.concurrency = Some(n),
                                    _ => {
                                        return Err(invalid(
                                            span,
                                            "`concurrency` is a number from 1 to 100",
                                        ));
                                    }
                                },
                                _ => {
                                    return Err(invalid(
                                        span,
                                        "`concurrency` is a number from 1 to 100",
                                    ));
                                }
                            },
                            _ => {
                                return Err(invalid(
                                    span,
                                    "`concurrency` is a number from 1 to 100",
                                ));
                            }
                        }
                    }
                    Some("rate") => {
                        if options.rate.is_some() {
                            return Err(invalid(option.path.span(), "`rate` is written once"));
                        }
                        let parsed = match &option.value {
                            Expr::Lit(literal) => match &literal.lit {
                                Lit::Str(text) => parse_rate(&text.value()),
                                _ => None,
                            },
                            _ => None,
                        };
                        let Some(rate) = parsed else {
                            return Err(invalid(
                                span,
                                "`rate` is `<count>/<period>` in text, such as `\"10/m\"`, `\"5/s\"`, `\"100/h\"` or `\"10/30s\"` (count from 1 to 10000)",
                            ));
                        };
                        options.rate = Some(rate);
                    }
                    Some(name @ ("backoff" | "timeout")) => {
                        let duration = match &option.value {
                            Expr::Lit(literal) => match &literal.lit {
                                Lit::Str(text) => {
                                    parse_duration(&text.value()).filter(|d| !d.is_zero())
                                }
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
                    Some("schedule") => {
                        let text = match &option.value {
                            Expr::Lit(literal) => match &literal.lit {
                                Lit::Str(text) => text.clone(),
                                _ => {
                                    return Err(schedule_error(
                                        span,
                                        "it is written in text: `schedule = \"0 3 * * *\"`",
                                    ));
                                }
                            },
                            _ => {
                                return Err(schedule_error(
                                    span,
                                    "it is written in text: `schedule = \"0 3 * * *\"`",
                                ));
                            }
                        };
                        if let Err(reason) = Cron::parse(&text.value()) {
                            return Err(schedule_error(span, &reason));
                        }
                        options.schedule = Some(text.value());
                    }
                    Some("unique") => {
                        return Err(invalid(
                            option.path.span(),
                            "`unique` takes no value: write `#[balise::job(unique)]`",
                        ));
                    }
                    _ => {
                        return Err(invalid(
                            option.path.span(),
                            "the options are `attempts`, `backoff`, `timeout`, `schedule`, `concurrency`, `rate` and `unique`",
                        ));
                    }
                }
            }
            Meta::List(list) => {
                return Err(invalid(
                    list.path.span(),
                    "the options are `attempts`, `backoff`, `timeout`, `schedule`, `concurrency`, `rate` and `unique`",
                ));
            }
        }
    }
    Ok(options)
}

fn schedule_error(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0062, &[("reason", reason)], &[])
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0060, &[("reason", reason)], &[])
}
