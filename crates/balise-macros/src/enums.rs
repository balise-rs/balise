//! `#[derive(Enum)]`: an enum without data, read and written as one of its values in
//! snake_case (`InProgress` is `"in_progress"`), as a field, a path parameter or a log value.

use balise_core::error_codes::CMP0028;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields};

use crate::error;

pub(crate) fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(invalid(
            input.generics.span(),
            "it cannot have generics or lifetimes",
        ));
    }
    let Data::Enum(data) = &input.data else {
        return Err(invalid(
            name.span(),
            "it derives on an enum, one variant per value",
        ));
    };
    if data.variants.is_empty() {
        return Err(invalid(name.span(), "it needs at least one variant"));
    }
    let mut idents = Vec::new();
    let mut values = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(invalid(
                variant.fields.span(),
                "a variant has no data: `Pending`, not `Pending(u32)`",
            ));
        }
        if let Some((_, discriminant)) = &variant.discriminant {
            return Err(invalid(
                discriminant.span(),
                "a variant has no value of its own: its text is its name in snake_case",
            ));
        }
        let value = snake_case(&variant.ident.to_string());
        if values.contains(&value) {
            return Err(invalid(
                variant.ident.span(),
                &format!("two variants are written `{value}`"),
            ));
        }
        idents.push(&variant.ident);
        values.push(value);
    }

    let private = quote!(::balise::__private);
    let indexes = 0..idents.len();
    let from_indexes = 0..idents.len();
    let listed: Vec<String> = values.iter().map(|v| format!("`{v}`")).collect();
    let param = format!("`{name}` ({})", listed.join(", "));
    let name_text = name.to_string();
    Ok(quote! {
        impl #private::Enum for #name {
            const VALUES: &'static [&'static str] = &[#(#values),*];
            fn index(&self) -> usize {
                match self { #(#name::#idents => #indexes,)* }
            }
            fn from_index(index: usize) -> #name {
                match index {
                    #(#from_indexes => #name::#idents,)*
                    _ => ::core::unreachable!(),
                }
            }
        }

        impl ::core::fmt::Display for #name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(#private::enums::text(self))
            }
        }

        impl #private::InputValue for #name {
            fn kind() -> &'static str {
                "enum"
            }
            fn expected() -> ::std::string::String {
                #private::enums::expected::<#name>()
            }
            fn from_json(value: #private::Value) -> ::core::option::Option<#name> {
                #private::enums::from_json(value)
            }
            fn from_text(text: &str) -> ::core::option::Option<#name> {
                #private::enums::parse(text)
            }
            fn read_json(
                value: #private::Value,
            ) -> ::core::result::Result<#name, ::std::string::String> {
                #private::read_text(value, #private::enums::parse)
            }
        }

        impl #private::OutputValue for #name {
            fn write_json(&self, out: &mut ::std::string::String) {
                #private::write_string(out, #private::enums::text(self));
            }
        }

        impl #private::FromParam for #name {
            const EXPECTED: &'static str = #param;
            fn from_param(text: &str) -> ::core::option::Option<#name> {
                #private::enums::parse(text)
            }
            fn to_param(&self) -> ::std::string::String {
                #private::enums::text(self).to_string()
            }
        }

        impl #private::Shaped for #name {
            fn shape() -> #private::Shape {
                #private::Shape::OneOf(<#name as #private::Enum>::VALUES)
            }
            fn store(&self) -> #private::Stored {
                #private::enums::store(self)
            }
            fn load(value: #private::Stored) -> ::core::result::Result<Self, ::std::string::String> {
                #private::enums::load(value)
            }
        }

        #private::dev! {
            impl #private::describe::DescribeInput for #name {
                fn describe(types: &mut #private::describe::Types) -> #private::describe::Type {
                    <#name as #private::describe::DescribeOutput>::describe(types)
                }
            }

            impl #private::describe::DescribeOutput for #name {
                fn describe(types: &mut #private::describe::Types) -> #private::describe::Type {
                    let declared = #private::describe::Declared {
                        path: ::core::concat!(::core::module_path!(), "::", #name_text),
                        file: ::core::file!(),
                        line: ::core::line!(),
                    };
                    types.values(declared, <#name as #private::Enum>::VALUES)
                }
            }
        }

        #private::fakes! {
            impl #private::fake::Fake for #name {
                fn fake(faker: &mut #private::fake::Faker, _: &#private::fake::Hint) -> #name {
                    #private::fake::variant(faker)
                }
            }

            impl #private::wire::SendJson for #name {
                fn write_sent(&self, out: &mut ::std::string::String) {
                    #private::write_string(out, #private::enums::text(self));
                }
            }

            impl #private::wire::ReadJson for #name {
                fn read_json(
                    value: #private::Value,
                ) -> ::core::result::Result<#name, ::std::string::String> {
                    #private::read_text(value, #private::enums::parse).map_err(|found| {
                        ::std::format!(
                            "expected {}, found {found}",
                            #private::enums::expected::<#name>()
                        )
                    })
                }
            }
        }

        impl #private::LogValue for #name {
            fn to_log_value(&self) -> #private::Value {
                #private::Value::String(#private::enums::text(self).into())
            }
        }
    })
}

/// `InProgress` gives `in_progress`, `HTTPError` gives `http_error`.
pub(crate) fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let after_lower = i > 0 && !chars[i - 1].is_uppercase() && chars[i - 1] != '_';
            let before_lower = i > 0
                && chars[i - 1].is_uppercase()
                && chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if after_lower || before_lower {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(*c);
        }
    }
    out
}

fn invalid(span: Span, reason: &str) -> syn::Error {
    error(span, CMP0028, &[("reason", reason)], &[])
}

#[cfg(test)]
mod tests {
    use super::snake_case;

    #[test]
    fn names_are_written_in_snake_case() {
        assert_eq!(snake_case("Pending"), "pending");
        assert_eq!(snake_case("InProgress"), "in_progress");
        assert_eq!(snake_case("HTTPError"), "http_error");
        assert_eq!(snake_case("Step2Done"), "step2_done");
    }
}
