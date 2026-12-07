//! Route attributes: `#[get("/orders/{id}")]` and the other methods.

use balise_core::error_codes::{CMP0001, CMP0002, CMP0003, CMP0004, CMP0005, CMP0018, CMP0048};
use proc_macro::TokenStream;
use proc_macro2::{Spacing, Span, TokenStream as TokenStream2, TokenTree};
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::parse::{ParseStream, Parser};
use syn::spanned::Spanned;
use syn::{FnArg, GenericArgument, ItemFn, LitInt, LitStr, PathArguments, ReturnType, Type};

use crate::error;

pub(crate) fn route(method: &str, attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute(method, false, attr, item)
}

/// `#[channel("/shops/{shop_id}/orders")]`: a `GET` route subscribed to, whose name becomes
/// the function that names one of its instances, to publish on.
pub(crate) fn channel(attr: TokenStream, item: TokenStream) -> TokenStream {
    attribute("Get", true, attr, item)
}

fn attribute(method: &str, channel: bool, attr: TokenStream, item: TokenStream) -> TokenStream {
    let item = TokenStream2::from(item);
    match expand(method, channel, attr.into(), item.clone()) {
        Ok(tokens) => tokens.into(),
        // Keep the function, so the only error shown is ours.
        Err(error) => {
            let error = error.to_compile_error();
            quote!(#error #item).into()
        }
    }
}

/// What a route attribute holds: `"/orders/{id}"`, then `page(default = …, max = …)`.
struct Attribute {
    path: LitStr,
    page: Option<Page>,
}

/// `page(default = 500, max = 5000)`, either bound optional.
struct Page {
    span: Span,
    default: Option<u32>,
    max: Option<u32>,
}

/// Parses the attribute of `function`, every error with its code.
fn parse_attribute(function: &str, input: ParseStream) -> syn::Result<Attribute> {
    let path: LitStr = input.parse().map_err(|problem| {
        let reason = "the path must be a string literal";
        error(problem.span(), CMP0005, &[("reason", reason)], &[])
    })?;
    let invalid_page = |span: Span, reason: &str| {
        error(
            span,
            CMP0018,
            &[("function", function), ("reason", reason)],
            &[],
        )
    };
    let mut page = None;
    while !input.is_empty() {
        input.parse::<syn::Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let name: syn::Ident = input.parse()?;
        if name != "page" {
            let reason = format!(
                "unknown option `{name}`: after the path, a route takes `page(default = …, max = …)`"
            );
            return Err(error(name.span(), CMP0005, &[("reason", &reason)], &[]));
        }
        if page.is_some() {
            return Err(invalid_page(name.span(), "it is declared twice"));
        }
        let content;
        syn::parenthesized!(content in input);
        let bounds = content.parse_terminated(
            |input: ParseStream| {
                let key: syn::Ident = input.parse()?;
                input.parse::<syn::Token![=]>()?;
                let value: LitInt = input.parse()?;
                Ok((key, value))
            },
            syn::Token![,],
        )?;
        let (mut default, mut max) = (None, None);
        for (key, value) in bounds {
            let slot = match key.to_string().as_str() {
                "default" => &mut default,
                "max" => &mut max,
                other => {
                    let reason = format!("unknown bound `{other}`; expected `default` or `max`");
                    return Err(invalid_page(key.span(), &reason));
                }
            };
            let number = value.base10_parse::<u32>().ok().filter(|n| *n > 0);
            let number = number
                .ok_or_else(|| invalid_page(value.span(), "bounds are whole numbers from 1"))?;
            if slot.replace(number).is_some() {
                let reason = format!("`{key}` is declared twice");
                return Err(invalid_page(key.span(), &reason));
            }
        }
        if default.is_none() && max.is_none() {
            return Err(invalid_page(
                name.span(),
                "it needs `default = …`, `max = …` or both",
            ));
        }
        if let (Some(default), Some(max)) = (default, max)
            && default > max
        {
            let reason = format!("`default` ({default}) is above `max` ({max})");
            return Err(invalid_page(name.span(), &reason));
        }
        page = Some(Page {
            span: name.span(),
            default,
            max,
        });
    }
    Ok(Attribute { path, page })
}

fn expand(
    method: &str,
    channel: bool,
    attr: TokenStream2,
    item: TokenStream2,
) -> syn::Result<TokenStream2> {
    let mut function: ItemFn = syn::parse2(item.clone()).map_err(|_| {
        error(
            item.span(),
            CMP0005,
            &[("reason", "a route attribute goes on a function")],
            &[],
        )
    })?;
    let function_name = function.sig.ident.to_string();
    let attribute = (|input: ParseStream| parse_attribute(&function_name, input)).parse2(attr)?;
    let path = attribute.path;
    let name = &function.sig.ident.clone();
    let name_text = name.to_string();
    let args = [("function", name_text.as_str())];

    let params = route_params(&path.value()).map_err(|reason| {
        error(
            path.span(),
            CMP0004,
            &[("path", &path.value()), ("reason", &reason)],
            &[],
        )
    })?;

    if function.sig.asyncness.is_none() {
        return Err(error(function.sig.fn_token.span(), CMP0001, &args, &args));
    }

    let mut bodies = Vec::new();
    // The `T` of `Body<T>`, whose files set the route's limits.
    let mut body_type = None;
    let mut reads_page = false;
    // The `T` of each `Query<T>`, which cannot have files.
    let mut queries = Vec::new();
    let mut path_values = 0;
    let mut types = Vec::new();
    // The `T` of each `State<T>`, checked at startup.
    let mut states = Vec::new();
    // `Path`, `Query` and `Body` give the value itself: true for each parameter to unwrap.
    let mut unwrap = Vec::new();
    for input in &function.sig.inputs {
        let FnArg::Typed(typed) = input else {
            return Err(error(
                input.span(),
                CMP0005,
                &[("reason", "a handler is a free function, without `self`")],
                &[],
            ));
        };
        match last_segment(&typed.ty) {
            Some(("Body", _)) => {
                bodies.push(typed.ty.span());
                body_type = inner_value(&typed.ty);
            }
            Some(("Path", arity)) => path_values += arity,
            _ if is_query(&typed.ty) => queries.extend(inner_value(&typed.ty)),
            _ => {}
        }
        if let Type::Path(path) = &*typed.ty
            && path
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident == "PageParams")
        {
            reads_page = true;
        }
        if let Some(state) = state_type(&typed.ty) {
            states.push(state);
        }
        types.push(typed.ty.clone());
        unwrap.push(inner_value(&typed.ty).is_some());
    }
    if bodies.len() > 1 {
        let count = bodies.len().to_string();
        return Err(error(
            bodies[1],
            CMP0002,
            &[("function", &name_text), ("count", &count)],
            &[],
        ));
    }
    if path_values != params.len() {
        return Err(error(
            function.sig.ident.span(),
            CMP0003,
            &[
                ("function", &name_text),
                ("path", &path.value()),
                ("found", &path_values.to_string()),
                ("expected", &params.len().to_string()),
            ],
            &[],
        ));
    }

    if let Some(page) = &attribute.page
        && !reads_page
    {
        return Err(error(
            page.span,
            CMP0018,
            &[
                ("function", &name_text),
                ("reason", "the handler does not read `page: PageParams`"),
            ],
            &[],
        ));
    }

    let event = match channel {
        true => Some(check_channel(
            &function,
            attribute.page.is_some(),
            reads_page || !bodies.is_empty() || !queries.is_empty(),
        )?),
        false => None,
    };
    // A channel's path values, each with the name the function that names it gives it.
    let path_args: Vec<(syn::Ident, Type)> = function
        .sig
        .inputs
        .iter()
        .filter_map(|input| match input {
            FnArg::Typed(typed) if matches!(last_segment(&typed.ty), Some(("Path", _))) => {
                Some(typed)
            }
            _ => None,
        })
        .enumerate()
        .map(|(i, typed)| {
            let name = match &*typed.pat {
                syn::Pat::Ident(ident) => ident.ident.clone(),
                _ => format_ident!("value_{}", i),
            };
            (
                name,
                inner_value(&typed.ty).unwrap_or_else(|| (*typed.ty).clone()),
            )
        })
        .collect();

    // The paths its body names that may be variants of an `AppError`, read before the body
    // moves: the description of the route resolves them against the registered ones.
    let mut raised = Vec::new();
    mentions(function.block.to_token_stream(), &mut raised);

    // The handler as compiled takes the values themselves: `id: Path<OrderId>` becomes
    // `id: OrderId`, so its body never writes `*id` or `.into_inner()`.
    for input in function.sig.inputs.iter_mut() {
        if let FnArg::Typed(typed) = input
            && let Some(inner) = inner_value(&typed.ty)
        {
            *typed.ty = inner;
        }
    }

    // A channel's handler goes under another name: its own names its instances.
    let topic = event.as_ref().map(|event| {
        let docs = function.attrs.iter().filter(|a| a.path().is_ident("doc"));
        let vis = &function.vis;
        let (names, types): (Vec<_>, Vec<_>) = path_args.iter().cloned().unzip();
        let private = quote!(::balise::__private);
        quote! {
            #(#docs)*
            #vis fn #name(#(#names: #types),*) -> #private::Topic<#event> {
                #[allow(unused_mut)]
                let mut values = ::std::vec::Vec::new();
                #(values.extend(#private::PathValue::to_params(&#names));)*
                #private::Topic::new(#path, values)
            }
        }
    });
    let handler = match channel {
        true => format_ident!("__balise_channel_{}", name),
        false => name.clone(),
    };
    if channel {
        function.sig.ident = handler.clone();
        function.vis = syn::Visibility::Inherited;
    }
    let invoke = format_ident!("__balise_invoke_{}", name);
    let describe = format_ident!("__balise_describe_{}", name);
    let description = format_ident!("__BALISE_DESCRIBE_{}", name_text.to_uppercase());

    let route = format_ident!("__BALISE_ROUTE_{}", name_text.to_uppercase());
    let method = format_ident!("{}", method);
    let values: Vec<_> = (0..types.len())
        .map(|i| format_ident!("__value_{}", i))
        .collect();
    let private = quote!(::balise::__private);
    let raised = raised.iter().map(|(path, span)| {
        let line = quote_spanned!(*span=> ::core::line!());
        quote!(#private::describe::Raised { path: #path, line: #line })
    });
    // Services first, then what the request carries that can be malformed (`Path`, `Query`,
    // `PageParams`), then `Body`, whatever the places in the signature: a request without a
    // session is answered `401` before its path, query or body says anything, and one that
    // another parameter rejects is answered before its body is read. The sort is stable, so
    // several `Path` values keep their order.
    let stage = |ty: &Type| match last_segment(ty) {
        Some(("Body", _)) => 2,
        Some(("Path", _)) => 1,
        _ if is_query(ty) || is_page_params(ty) => 1,
        _ => 0,
    };
    let mut order: Vec<usize> = (0..types.len()).collect();
    order.sort_by_key(|i| stage(&types[*i]));
    let extractions: Vec<_> = order
        .iter()
        .map(|i| (&values[*i], &types[*i], &unwrap[*i]))
        .map(|(value, ty, unwrap)| {
            let unwrap = match unwrap {
                true => quote!(let #value = #value.__into_value();),
                false => quote!(),
            };
            quote_spanned! {ty.span()=>
                let #value = match ::balise::__private::extract::<#ty>(&mut request).await {
                    ::std::result::Result::Ok(value) => value,
                    ::std::result::Result::Err(response) => return response,
                };
                #unwrap
            }
        })
        .collect();
    let output = match &function.sig.output {
        ReturnType::Default => quote_spanned!(function.sig.ident.span()=> ()),
        ReturnType::Type(_, ty) => quote!(#ty),
    };

    let files = match &body_type {
        Some(body) => quote_spanned!(body.span()=> <#body as #private::Input>::FILES),
        None => quote!(&[]),
    };
    let page = match (reads_page, &attribute.page) {
        (false, _) => quote!(::core::option::Option::None),
        (true, page) => {
            let bound = |bound: Option<u32>| match bound {
                Some(n) => quote!(::core::option::Option::Some(#n)),
                None => quote!(::core::option::Option::None),
            };
            let default = bound(page.as_ref().and_then(|p| p.default));
            let max = bound(page.as_ref().and_then(|p| p.max));
            quote!(::core::option::Option::Some(#private::PageDeclared {
                default: #default,
                max: #max,
            }))
        }
    };

    // Checked by `cargo check`, unlike an assertion inside a generic function.
    let no_files = queries.iter().map(|query| {
        quote_spanned! {query.span()=>
            const _: () = ::core::assert!(
                <#query as #private::Input>::FILES.is_empty(),
                "CMP0017: an `Input` with `File` fields is read with `Body<T>`, never `Query<T>`; more: balise explain CMP0017",
            );
        }
    });

    Ok(quote! {
        #function

        #topic

        #(#no_files)*

        #[doc(hidden)]
        fn #invoke(mut request: #private::Request) -> #private::ResponseFuture {
            ::std::boxed::Box::pin(async move {
                #(#extractions)*
                #private::respond::<#output>(#handler(#(#values),*).await, &request)
            })
        }

        #private::dev! {
            #[doc(hidden)]
            fn #describe(route: &mut #private::describe::RouteBuilder) {
                #[allow(unused_imports)]
                use #private::describe::{NoParam as _, NoResponse as _, ParamProbe as _, ResponseProbe as _};
                #((&#private::describe::Probe::<#types>::new()).param(route);)*
                (&#private::describe::Probe::<#output>::new()).response(route);
            }

            #private::__register_route_description!(#description, #private::describe::RouteDescription {
                module: ::core::module_path!(),
                function: #name_text,
                describe: #describe,
                raised: &[#(#raised),*],
            });
        }

        #private::__register_route!(#route, #private::Route {
            method: #private::Method::#method,
            path: #path,
            module: ::core::module_path!(),
            function: #name_text,
            file: ::core::file!(),
            line: ::core::line!(),
            invoke: #invoke,
            states: &[#(#private::StateKey::of::<#states>),*],
            files: #files,
            page: #page,
            channel: #channel,
            answers: {
                fn answers() -> #private::Answers {
                    #[allow(unused_imports)]
                    use #private::{KnownAnswers as _, UnknownAnswers as _};
                    (&#private::AnswersOf::<#output>::new()).answers()
                }
                answers
            },
        });
    })
}

/// The `E` of a channel's `Result<Channel<E>>`, or why it cannot be a channel: it reads a
/// body, a query or a page.
fn check_channel(function: &ItemFn, declares_page: bool, reads_more: bool) -> syn::Result<Type> {
    let name = function.sig.ident.to_string();
    let refuse = |span: Span, reason: &str, fix: &str| {
        error(
            span,
            CMP0048,
            &[("function", &name), ("reason", reason)],
            &[("fix", fix)],
        )
    };
    if declares_page || reads_more {
        return Err(refuse(
            function.sig.inputs.span(),
            "it reads a body, a query or a page: a client subscribes with the path alone",
            "Read only `Path<T>` values and services; put what varies in the path.",
        ));
    }
    let returns = |span: Span| {
        refuse(
            span,
            "it does not return `Result<Channel<E>>`",
            "Return `Result<Channel<E>>`, `E` the `Output` of its events, with `Ok(Channel::open())`.",
        )
    };
    let ReturnType::Type(_, ty) = &function.sig.output else {
        return Err(returns(function.sig.ident.span()));
    };
    let generic = |ty: &Type, wanted: &str| -> Option<Type> {
        let Type::Path(path) = ty else { return None };
        let segment = path.path.segments.last()?;
        if segment.ident != wanted {
            return None;
        }
        let PathArguments::AngleBracketed(args) = &segment.arguments else {
            return None;
        };
        match args.args.first()? {
            GenericArgument::Type(inner) => Some(inner.clone()),
            _ => None,
        }
    };
    let channel = generic(ty, "Result").unwrap_or_else(|| (**ty).clone());
    generic(&channel, "Channel").ok_or_else(|| returns(ty.span()))
}

/// The paths of `tokens` whose last two segments are written like a type and a variant,
/// `OrderError::Cancelled`, each once, with where it first appears; macro arguments included.
pub(crate) fn mentions(tokens: TokenStream2, found: &mut Vec<(String, Span)>) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    let colons = |at: usize| {
        matches!(
            (tokens.get(at), tokens.get(at + 1)),
            (Some(TokenTree::Punct(a)), Some(TokenTree::Punct(b)))
                if a.as_char() == ':' && a.spacing() == Spacing::Joint && b.as_char() == ':'
        )
    };
    let mut at = 0;
    while at < tokens.len() {
        match &tokens[at] {
            TokenTree::Group(group) => {
                mentions(group.stream(), found);
                at += 1;
            }
            TokenTree::Ident(first) => {
                let mut segments = vec![first.to_string()];
                let mut next = at + 1;
                while colons(next) {
                    let Some(TokenTree::Ident(segment)) = tokens.get(next + 2) else {
                        break;
                    };
                    segments.push(segment.to_string());
                    next += 3;
                }
                let camel = |word: &String| {
                    word.starts_with(|c: char| c.is_ascii_uppercase())
                        && word.chars().any(|c| c.is_ascii_lowercase())
                };
                if let [.., ty, variant] = segments.as_slice()
                    && camel(ty)
                    && camel(variant)
                {
                    let path = segments.join("::");
                    if !found.iter().any(|(p, _)| *p == path) {
                        found.push((path, first.span()));
                    }
                }
                at = next;
            }
            _ => at += 1,
        }
    }
}

/// The parameter names of a route path, or why the path is invalid.
fn route_params(path: &str) -> Result<Vec<String>, String> {
    if !path.starts_with('/') {
        return Err("it must start with `/`".into());
    }
    if path == "/" {
        return Ok(Vec::new());
    }
    if path.ends_with('/') {
        return Err("it must not end with `/`".into());
    }
    if path.contains(['?', '#']) {
        return Err("query strings and fragments are not part of a route".into());
    }
    if path == "/_channels" || path.starts_with("/_channels/") {
        return Err(
            "`/_channels` is Balise's: the channels of a page are subscribed to there".into(),
        );
    }
    let mut names = Vec::new();
    for segment in path[1..].split('/') {
        if segment.is_empty() {
            return Err("it has an empty segment (`//`)".into());
        }
        let opens = segment.contains('{');
        let closes = segment.contains('}');
        if !opens && !closes {
            continue;
        }
        let Some(name) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            return Err(format!(
                "`{segment}`: a parameter is a whole segment, such as `{{id}}`"
            ));
        };
        let snake = !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !snake {
            return Err(format!("`{{{name}}}`: parameter names are snake_case"));
        }
        if names.iter().any(|n| n == name) {
            return Err(format!("`{{{name}}}` appears twice"));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// The last segment of a type path, with the number of path values it reads when it is
/// `Path<T>` (the arity of a tuple, 1 otherwise).
pub(crate) fn last_segment(ty: &Type) -> Option<(&'static str, usize)> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    let name = match segment.ident.to_string().as_str() {
        "Body" => "Body",
        "Path" => "Path",
        _ => return None,
    };
    let arity = match &segment.arguments {
        PathArguments::AngleBracketed(args) => match args.args.first() {
            Some(GenericArgument::Type(Type::Tuple(tuple))) => tuple.elems.len(),
            _ => 1,
        },
        _ => 1,
    };
    Some((name, arity))
}

fn is_page_params(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == "PageParams"))
}

fn is_query(ty: &Type) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == "Query"))
}

/// For `State<T>`, the `T`.
fn state_type(ty: &Type) -> Option<Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    if segment.ident != "State" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first()? {
        GenericArgument::Type(inner) => Some(inner.clone()),
        _ => None,
    }
}

/// For `Path<T>`, `Query<T>` and `Body<T>`, the `T` the handler receives.
fn inner_value(ty: &Type) -> Option<Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    if !matches!(
        segment.ident.to_string().as_str(),
        "Path" | "Query" | "Body"
    ) {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first()? {
        GenericArgument::Type(inner) => Some(inner.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::route_params;

    #[test]
    fn route_paths_are_checked() {
        assert_eq!(route_params("/"), Ok(vec![]));
        assert_eq!(
            route_params("/orders/{id}/lines/{line_id}"),
            Ok(vec!["id".into(), "line_id".into()])
        );
        for bad in [
            "orders",
            "/orders/",
            "/orders//x",
            "/orders?x",
            "/orders/id-{id}",
            "/orders/{Id}",
            "/a/{x}/b/{x}",
            "/orders/{}",
            "/_channels",
            "/_channels/x",
        ] {
            assert!(route_params(bad).is_err(), "{bad}");
        }
    }
}
