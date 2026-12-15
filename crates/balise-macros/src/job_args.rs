//! `#[derive(JobArgs)]`: the payload of a job, written as JSON when it is queued and read
//! when it runs.

use balise_core::error_codes::CMP0061;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, PathArguments, Type};

use crate::error;

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(invalid(
            input.generics.span(),
            "it cannot have generics or lifetimes",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(invalid(
            name.span(),
            "it derives on a struct with named fields",
        ));
    };
    let named = match &data.fields {
        Fields::Named(named) => named.named.iter().collect::<Vec<_>>(),
        Fields::Unit => Vec::new(),
        Fields::Unnamed(fields) => {
            return Err(invalid(
                fields.span(),
                "its fields are named: `listing: Id<Listing>`",
            ));
        }
    };
    let private = quote!(::balise::__private);
    let mut idents = Vec::new();
    let mut texts = Vec::new();
    let mut reads = Vec::new();
    for field in &named {
        let ident = field.ident.as_ref().expect("a named field");
        let text = ident.to_string();
        let (inner, optional) = match option_of(&field.ty) {
            Some(inner) => (inner, true),
            None => (&field.ty, false),
        };
        reads.push(match optional {
            true => quote!(#ident: __reading.take_optional::<#inner>(#text)?),
            false => quote!(#ident: __reading.take::<#inner>(#text)?),
        });
        idents.push(ident);
        texts.push(text);
    }
    let firsts = (0..idents.len()).map(|i| i == 0);
    Ok(quote! {
        impl #private::JobArgs for #name {
            fn to_json(&self) -> ::std::string::String {
                let mut __out = ::std::string::String::new();
                #private::job_write::open(&mut __out);
                #(#private::job_write::field(&mut __out, #firsts, #texts, &self.#idents);)*
                #private::job_write::close(&mut __out);
                __out
            }

            fn from_json(__text: &str) -> ::core::result::Result<Self, ::std::string::String> {
                let mut __reading = #private::JobReading::of(__text)?;
                let _ = &mut __reading;
                ::core::result::Result::Ok(#name { #(#reads),* })
            }
        }

        // What `#[balise::job(schedule = …)]` refuses: a scheduled job takes no payload.
        impl #name {
            #[doc(hidden)]
            #[allow(dead_code)]
            #[deprecated(note = "CMP0060: a job with a `schedule` takes no payload, only services. fix: remove this parameter, or remove `schedule` to queue the job with `jobs.enqueue`. more: balise explain CMP0060")]
            pub const __BALISE_JOB_PAYLOAD: () = ();
        }
    })
}

/// `T` of `Option<T>`.
fn option_of(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    if segment.ident != "Option" {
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
    error(span, CMP0061, &[("reason", reason)], &[])
}
