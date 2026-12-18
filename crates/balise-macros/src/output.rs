//! `#[derive(Output)]`: writes a struct as JSON, fields in declaration order.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::DeriveInput;
use syn::ext::IdentExt;
use syn::spanned::Spanned;

use crate::input::{named_fields, unknown};

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let fields = named_fields(&input, "Output")?;

    let mut from = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("output")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("from") {
                from = Some(meta.value()?.parse::<syn::Path>()?);
                Ok(())
            } else {
                Err(unknown(&meta, "Output", "`from = …`"))
            }
        })?;
    }

    // A field computed from the row: `#[output(from = |order| order.photo.is_some())]`.
    let mut computed: Vec<Option<syn::Expr>> = Vec::new();
    for field in fields.iter() {
        let mut expr = None;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("output")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("from") && expr.is_none() {
                    expr = Some(meta.value()?.parse::<syn::Expr>()?);
                    Ok(())
                } else {
                    Err(unknown(
                        &meta,
                        "Output",
                        "`from = |row| …`, once, on a field",
                    ))
                }
            })?;
        }
        if let Some(expr) = &expr
            && from.is_none()
        {
            return Err(crate::input::invalid(
                expr.span(),
                "Output",
                "a field computed with `from = …` needs `#[output(from = Model)]` on the struct, for the row it is computed from",
            ));
        }
        computed.push(expr);
    }

    let private = quote!(::balise::__private);
    let writes = fields.iter().enumerate().map(|(i, field)| {
        let ident = field.ident.as_ref().expect("named fields");
        let json_name = ident.unraw().to_string();
        let first = i == 0;
        quote_spanned! {field.ty.span()=>
            #private::write_field(__balise_out, #first, #json_name, &self.#ident);
        }
    });

    // The model it is made from, as its description names it.
    let from_name = match &from {
        Some(path) => {
            let name = path.segments.last().map(|s| s.ident.to_string());
            quote!(::core::option::Option::Some(#name))
        }
        None => quote!(::core::option::Option::None),
    };

    // `#[output(from = Order)]`: `order.into()` copies the fields of the same name, a loaded
    // relation as its view: `shop: ShopView` from `shop: BelongsTo<Shop>`, `lines: Vec<LineView>`
    // from `lines: HasMany<Line>`.
    let from = from.map(|source| {
        // The computed fields read the row before the others take theirs out of it.
        let lets = fields.iter().zip(&computed).filter_map(|(field, expr)| {
            let ident = field.ident.as_ref().expect("named fields");
            let (ty, expr) = (&field.ty, expr.as_ref()?);
            Some(quote_spanned!(expr.span()=>
                let #ident: #ty = #private::computed::<#source, #ty>(&__balise_source, #expr);
            ))
        });
        let copies = fields.iter().zip(&computed).map(|(field, expr)| {
            let ident = field.ident.as_ref().expect("named fields");
            if expr.is_some() {
                return quote!(#ident);
            }
            // A field typed as an id takes the id of a relation, `category: CategoryId` from
            // `BelongsTo<Category>`, and any other field as it is.
            match is_id(&field.ty) {
                true => quote_spanned!(ident.span()=>
                    #ident: {
                        #[allow(unused_imports)]
                        use #private::{PlainField as _, RelationId as _};
                        #private::OutputField::new(__balise_source.#ident).into_field()
                    }
                ),
                false => quote_spanned!(ident.span()=>
                    #ident: {
                        #[allow(unused_imports)]
                        use #private::{PlainField as _, RelationField as _};
                        #private::OutputField::new(__balise_source.#ident).into_field()
                    }
                ),
            }
        });
        quote! {
            impl ::core::convert::From<#source> for #name {
                fn from(__balise_source: #source) -> Self {
                    // A relation becomes the view of what it loaded, or its id; any other
                    // field is copied as it is.
                    #(#lets)*
                    Self { #(#copies),* }
                }
            }
        }
    });

    // Read back from a response, by a test: dev and test builds only.
    let name_text = name.to_string();
    let reads = fields.iter().map(|field| {
        let ident = field.ident.as_ref().expect("named fields");
        let ty = &field.ty;
        let json_name = ident.unraw().to_string();
        quote_spanned! {ty.span()=>
            #ident: (&#private::wire::Field::<#ty>::new()).read(&mut __balise_fields, #json_name)?
        }
    });
    let read = quote! {
        #private::fakes! {
            impl #private::wire::ReadJson for #name {
                fn read_json(
                    value: #private::Value,
                ) -> ::core::result::Result<#name, ::std::string::String> {
                    #[allow(unused_imports)]
                    use #private::wire::{NoRead as _, ReadField as _};
                    #[allow(unused_mut)]
                    let mut __balise_fields = #private::wire::Fields::of(value, #name_text)?;
                    ::core::result::Result::Ok(#name { #(#reads),* })
                }
            }
        }
    };

    // Its description, for `balise introspect` and the generated client: dev builds only.
    let described = fields.iter().map(|field| {
        let ident = field.ident.as_ref().expect("named fields");
        let ty = &field.ty;
        let json_name = ident.unraw().to_string();
        quote! {
            #private::describe::OutputField {
                name: #json_name,
                ty: (&#private::describe::Probe::<#ty>::new()).output(types),
            }
        }
    });
    let describe = quote! {
        #private::dev! {
            impl #private::describe::DescribeOutput for #name {
                fn describe(types: &mut #private::describe::Types) -> #private::describe::Type {
                    let declared = #private::describe::Declared {
                        path: ::core::concat!(::core::module_path!(), "::", #name_text),
                        file: ::core::file!(),
                        line: ::core::line!(),
                    };
                    types.output(declared, #from_name, |types| {
                        #[allow(unused_imports)]
                        use #private::describe::{NoOutput as _, OutputProbe as _};
                        ::std::vec![#(#described),*]
                    })
                }
            }
        }
    };

    Ok(quote! {
        #read
        #describe
        impl #private::AModelIsNeverAnOutput for #name {}

        impl #private::Output for #name {
            fn write_json(&self, __balise_out: &mut ::std::string::String) {
                __balise_out.push('{');
                #(#writes)*
                __balise_out.push('}');
            }
        }
        #from
    })
}

/// Whether a field's type is an id: `Id<Shop>`, `ShopId`, or one of them in an `Option`.
fn is_id(ty: &syn::Type) -> bool {
    let syn::Type::Path(path) = ty else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    let name = last.ident.to_string();
    if name == "Option"
        && let syn::PathArguments::AngleBracketed(args) = &last.arguments
        && let Some(syn::GenericArgument::Type(inner)) = args.args.first()
    {
        return is_id(inner);
    }
    name == "Id" || (name.len() > 2 && name.ends_with("Id"))
}
