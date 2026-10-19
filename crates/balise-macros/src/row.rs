//! `#[derive(Row)]`: a struct that `db.sql` reads the rows of raw SQL into, each field from
//! the column of its name.

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;
use syn::ext::IdentExt;

use crate::input::named_fields;

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let fields = named_fields(&input, "Row")?;
    let private = quote!(::balise::__private);
    let reads = fields.iter().map(|field| {
        let ident = field.ident.as_ref().expect("named fields");
        let column = ident.unraw().to_string();
        quote! { #ident: #private::orm::row_column(names, &mut values, #column)? }
    });
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #private::orm::Row for #name #ty_generics #where_clause {
            fn from_row(
                names: &[::std::string::String],
                mut values: ::std::vec::Vec<#private::Stored>,
            ) -> ::core::result::Result<Self, ::std::string::String> {
                ::core::result::Result::Ok(#name { #(#reads),* })
            }
        }
    })
}
