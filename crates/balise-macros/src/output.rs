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

    // What a field takes its value from, when it is not the model's: computed from the row,
    // `#[output(from = |order| order.photo.is_some())]`, or given by the handler,
    // `#[output(given)]`.
    let mut sources = Vec::new();
    for field in fields.iter() {
        let mut source = Source::Model;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("output")) {
            attr.parse_nested_meta(|meta| {
                let given = meta.path.is_ident("given");
                if !given && !meta.path.is_ident("from") {
                    return Err(unknown(&meta, "Output", "`from = |row| …` or `given`"));
                }
                if !matches!(source, Source::Model) {
                    return Err(crate::input::invalid(
                        meta.path.span(),
                        "Output",
                        "a field takes one `from = |row| …` or one `given`",
                    ));
                }
                source = if given {
                    Source::Given(meta.path.span())
                } else {
                    Source::Computed(Box::new(meta.value()?.parse()?))
                };
                Ok(())
            })?;
        }
        let refused = match &source {
            Source::Computed(expr) if from.is_none() => Some((
                expr.span(),
                "a field computed with `from = …` needs `#[output(from = Model)]` on the struct, for the row it is computed from",
            )),
            Source::Given(span) if from.is_none() => Some((
                *span,
                "a `given` field needs `#[output(from = Model)]` on the struct; without it the view is built as a struct literal, which names every field",
            )),
            Source::Computed(expr) if is_placeholder(expr) => Some((
                expr.span(),
                "this closure is a placeholder, sent by every route that does not overwrite it; write `#[output(given)]` on the field and give its value to `View::from(row, value)`",
            )),
            _ => None,
        };
        if let Some((span, reason)) = refused {
            return Err(crate::input::invalid(span, "Output", reason));
        }
        sources.push(source);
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
    //
    // With a `given` field there is no `From`: the view is built by `View::from(row, value, …)`,
    // so that no route leaves the value out.
    let vis = &input.vis;
    let from = from.map(|source| {
        // The computed fields read the row before the others take theirs out of it.
        let lets = fields.iter().zip(&sources).filter_map(|(field, from_of)| {
            let ident = field.ident.as_ref().expect("named fields");
            let ty = &field.ty;
            let Source::Computed(expr) = from_of else {
                return None;
            };
            Some(quote_spanned!(expr.span()=>
                let #ident: #ty = #private::computed::<#source, #ty>(&__balise_source, #expr);
            ))
        });
        let copies = fields.iter().zip(&sources).map(|(field, from_of)| {
            let ident = field.ident.as_ref().expect("named fields");
            if !matches!(from_of, Source::Model) {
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
        // The values the handler gives, in declaration order.
        let given: Vec<_> = fields
            .iter()
            .zip(&sources)
            .filter(|(_, from_of)| matches!(from_of, Source::Given(_)))
            .map(|(field, _)| {
                let (ident, ty) = (&field.ident, &field.ty);
                quote_spanned!(ty.span()=> #ident: #ty)
            })
            .collect();
        // A relation becomes the view of what it loaded, or its id; any other field is copied
        // as it is.
        let body = quote! {
            #(#lets)*
            Self { #(#copies),* }
        };
        if given.is_empty() {
            return quote! {
                impl ::core::convert::From<#source> for #name {
                    fn from(__balise_source: #source) -> Self {
                        #body
                    }
                }
            };
        }
        quote! {
            impl #name {
                // A view built as a literal only, or a model less visible than the view, is
                // correct code.
                #[allow(dead_code, private_interfaces, clippy::too_many_arguments)]
                #vis fn from(__balise_source: #source, #(#given),*) -> Self {
                    #body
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

/// Where a field of the view takes its value from.
enum Source {
    Model,
    Computed(Box<syn::Expr>),
    Given(proc_macro2::Span),
}

/// Whether a `from = …` is a closure that only stands in for a value: its body is an empty
/// value written out. A constant that says something, `|_| "order".to_string()`, is not one.
fn is_placeholder(expr: &syn::Expr) -> bool {
    let syn::Expr::Closure(closure) = expr else {
        return false;
    };
    is_empty_value(&closure.body)
}

/// `None`, `0`, `0.0`, `false`, `""`, `String::new()`, `"".into()`, `Vec::new()`, `vec![]`,
/// `Default::default()` or `T::default()`.
fn is_empty_value(expr: &syn::Expr) -> bool {
    use syn::{Expr, Lit};
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Int(n) => n.base10_digits() == "0",
            Lit::Float(n) => n.base10_parse::<f64>().is_ok_and(|n| n == 0.0),
            Lit::Bool(b) => !b.value,
            Lit::Str(s) => s.value().is_empty(),
            _ => false,
        },
        Expr::Path(path) => path.path.segments.last().is_some_and(|s| s.ident == "None"),
        Expr::Macro(m) => m.mac.path.is_ident("vec") && m.mac.tokens.is_empty(),
        Expr::MethodCall(call) => {
            (call.method == "into" || call.method == "to_string" || call.method == "to_owned")
                && matches!(&*call.receiver, Expr::Lit(l) if matches!(&l.lit, Lit::Str(s) if s.value().is_empty()))
        }
        Expr::Call(call) if call.args.is_empty() => {
            let Expr::Path(path) = &*call.func else {
                return false;
            };
            let mut names = path.path.segments.iter().rev().map(|s| &s.ident);
            match names.next() {
                Some(last) if last == "default" => true,
                Some(last) if last == "new" => {
                    names.next().is_some_and(|ty| ty == "Vec" || ty == "String")
                }
                _ => false,
            }
        }
        Expr::Block(block) if block.label.is_none() => match &block.block.stmts[..] {
            [syn::Stmt::Expr(inner, None)] => is_empty_value(inner),
            _ => false,
        },
        Expr::Paren(paren) => is_empty_value(&paren.expr),
        Expr::Group(group) => is_empty_value(&group.expr),
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use super::is_placeholder;

    fn placeholder(closure: &str) -> bool {
        is_placeholder(&syn::parse_str(closure).expect("an expression"))
    }

    #[test]
    fn an_empty_value_written_out_is_a_placeholder() {
        for body in [
            "None",
            "Option::None",
            "0",
            "0u64",
            "0.0",
            "false",
            "\"\"",
            "String::new()",
            "\"\".into()",
            "\"\".to_string()",
            "Vec::new()",
            "Vec::<u32>::new()",
            "vec![]",
            "Default::default()",
            "Status::default()",
            "<Status as Default>::default()",
            "{ None }",
            "(0)",
        ] {
            for param in ["_", "_row", "_: &Order", "order"] {
                let closure = format!("|{param}| {body}");
                assert!(placeholder(&closure), "{closure}");
            }
        }
    }

    #[test]
    fn a_value_that_says_something_is_not() {
        for closure in [
            "|_| \"order\".to_string()",
            "|_| 1",
            "|_| 0.5",
            "|_| true",
            "|_| \"-\"",
            "|_| Some(0)",
            "|_| vec![0]",
            "|_| Status::new()",
            "|order| order.note.is_none()",
            "|order| order.lines.len()",
            "empty",
        ] {
            assert!(!placeholder(closure), "{closure}");
        }
    }
}
