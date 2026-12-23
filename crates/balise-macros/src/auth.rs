//! `#[auth::user]`: the app's user model, as sign-in reads it. It checks the fields sign-in
//! needs, then gives the model `authenticate` and writes `CurrentUser` next to it.

use balise_core::error_codes::CMP0049;
use proc_macro2::{Span, TokenStream, TokenTree};
use quote::quote;
use syn::spanned::Spanned;
use syn::{Field, Fields, Ident, ItemStruct, Type};

pub(crate) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let model: ItemStruct = syn::parse2(item.clone()).map_err(|_| {
        syn::Error::new(
            Span::call_site(),
            CMP0049.report(
                &[("model", "this item"), ("reason", "it goes on a struct")],
                &[(
                    "fix",
                    "Put `#[auth::user]` on the user model, above `#[derive(Model)]`.",
                )],
            ),
        )
    })?;
    let name = &model.ident;
    let refuse = |span: Span, reason: &str, fix: &str| {
        syn::Error::new(
            span,
            CMP0049.report(
                &[("model", &name.to_string()), ("reason", reason)],
                &[("fix", fix)],
            ),
        )
    };
    if !attr.is_empty() {
        return Err(refuse(
            attr.span(),
            "it takes no arguments",
            "Write `#[auth::user]`: the identifier is the field the model has, `email` or `username`.",
        ));
    }
    let Fields::Named(fields) = &model.fields else {
        return Err(refuse(
            name.span(),
            "it has no named fields",
            "Declare the model with named fields: `pub email: String`.",
        ));
    };
    let field = |wanted: &str| {
        fields
            .named
            .iter()
            .find(|f| f.ident.as_ref().is_some_and(|i| i == wanted))
    };
    let identifier = match (field("email"), field("username")) {
        (Some(_), Some(username)) => {
            return Err(refuse(
                username.span(),
                "it has both `email` and `username`",
                "Keep the field users sign in with: `email`, or `username`; the other can be a field of another name.",
            ));
        }
        (Some(email), None) => email,
        (None, Some(username)) => username,
        (None, None) => {
            return Err(refuse(
                name.span(),
                "it has neither `email` nor `username`, the field users sign in with",
                "Add `#[field(unique, email, length(max = 254))] pub email: String`, or `#[field(unique, length(min = 3, max = 32))] pub username: String`.",
            ));
        }
    };
    let identifier_name = identifier.ident.clone().expect("a named field");
    if !is_type(&identifier.ty, "String") {
        return Err(refuse(
            identifier.ty.span(),
            &format!("`{identifier_name}` is not a `String`"),
            &format!("Declare it `pub {identifier_name}: String`."),
        ));
    }
    if !declares_unique(identifier) {
        return Err(refuse(
            identifier_name.span(),
            &format!("`{identifier_name}` is not declared unique"),
            &format!(
                "Declare it `#[field(unique)]`: two accounts with one {identifier_name} could not be told apart at sign-in."
            ),
        ));
    }
    match field("password_hash") {
        Some(hash) if is_type(&hash.ty, "String") => {}
        Some(hash) => {
            return Err(refuse(
                hash.ty.span(),
                "`password_hash` is not a `String`",
                "Declare it `pub password_hash: String`.",
            ));
        }
        None => {
            return Err(refuse(
                name.span(),
                "it has no `password_hash`",
                "Add `pub password_hash: String`: the hash of `balise::auth::hash_password`, never the password.",
            ));
        }
    }
    let by_email = identifier_name == "email";
    let confirmed = match (by_email, field("confirmed_at")) {
        (true, Some(confirmed)) if is_option_of(&confirmed.ty, "DateTime") => {
            quote!(self.confirmed_at.is_some())
        }
        (true, Some(confirmed)) => {
            return Err(refuse(
                confirmed.ty.span(),
                "`confirmed_at` is not an `Option<DateTime>`",
                "Declare it `pub confirmed_at: Option<DateTime>`: none until the email is confirmed.",
            ));
        }
        (true, None) => {
            return Err(refuse(
                name.span(),
                "it signs in by email without `confirmed_at`",
                "Add `pub confirmed_at: Option<DateTime>`: an account signs in once its email is confirmed.",
            ));
        }
        (false, _) => quote!(true),
    };

    let confirm = match by_email {
        true => quote! {
            let update = <#name as ::balise::__private::orm::Read>::query()
                .filter(|user| user.id.eq(id))
                .update(db, |user| {
                    user.confirmed_at
                        .set(::balise::__private::DateTime::now())
                });
            async move { update.await.map(|_| ()) }
        },
        false => quote! {
            let _ = (db, id);
            async { ::core::result::Result::Ok(()) }
        },
    };
    let vis = &model.vis;
    let links = match by_email {
        true => links(name, vis),
        false => TokenStream::new(),
    };
    let private = quote!(::balise::__private);
    let identifier_text = identifier_name.to_string();
    let doc = format!(
        "The user whose {identifier_text} and password these are, or `401` (`AUTH0001`), the same error in the same time whether an account has this {identifier_text} or not. Failed attempts are counted per {identifier_text}: too many, and it waits (`AUTH0003`)."
    );
    let param = Ident::new(&identifier_text, identifier_name.span());
    Ok(quote! {
        #item

        impl #private::auth::AuthUser for #name {
            const IDENTIFIER: &'static str = #identifier_text;

            fn find(
                db: #private::orm::Db,
                identifier: ::std::string::String,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<::core::option::Option<#name>, #private::Error>,
            > + ::core::marker::Send {
                let first = <#name as #private::orm::Read>::query()
                    .filter(|user| user.#identifier_name.eq(identifier))
                    .first(db);
                async move { first.await }
            }

            fn password_hash(&self) -> &str {
                &self.password_hash
            }

            fn confirmed(&self) -> bool {
                #confirmed
            }

            fn set_password_hash(
                db: #private::orm::Db,
                id: #private::orm::Id<#name>,
                hash: ::std::string::String,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<(), #private::Error>,
            > + ::core::marker::Send {
                let update = <#name as #private::orm::Read>::query()
                    .filter(|user| user.id.eq(id))
                    .update(db, |user| user.password_hash.set(hash));
                async move { update.await.map(|_| ()) }
            }

            fn confirm(
                db: #private::orm::Db,
                id: #private::orm::Id<#name>,
            ) -> impl ::core::future::Future<
                Output = ::core::result::Result<(), #private::Error>,
            > + ::core::marker::Send {
                #confirm
            }
        }

        // `./app user …`: the commands of accounts are for this model.
        #private::auth::__register_user_model!(#name);

        impl #name {
            #[doc = #doc]
            // Given to every user model: an app may sign in otherwise.
            #[allow(dead_code)]
            #vis async fn authenticate(
                db: #private::orm::Db,
                #param: &str,
                password: &str,
            ) -> ::core::result::Result<#name, #private::Error> {
                #private::auth::authenticate::<#name>(db, #param, password).await
            }
        }

        /// The signed-in user of the request, by id: a handler parameter, `user: CurrentUser`,
        /// or `401` (`AUTH0004`) without a session.
        #[allow(dead_code)]
        #vis type CurrentUser = ::balise::auth::Current<#name>;

        #links

        // `balise page --as`, in a dev build: a session of this model's user.
        #private::dev! {
            #private::__register_dev_sign_in!(|identifier| {
                ::std::boxed::Box::pin(#private::auth::dev_sign_in::<#name>(identifier))
            });
        }
    })
}

/// By email, the links of mails: `user.link(db, purpose)` and `User::redeem(db, purpose,
/// token)`, and the check, at startup and in `config check`, that production knows the app's address.
fn links(name: &Ident, vis: &syn::Visibility) -> TokenStream {
    let private = quote!(::balise::__private);
    let check = Ident::new(
        &format!("__BALISE_LINKS_{}", name.to_string().to_uppercase()),
        name.span(),
    );
    quote! {
        impl #name {
            /// A link for this user, to send in a mail: `{app.url}/confirm-email?token=…` or
            /// `/reset-password?token=…`, which works once, until `auth.confirm_ttl` or
            /// `auth.reset_ttl`. The links sent before for this purpose stop working. None
            /// after 3 links of this purpose in an hour: send no mail, and answer as usual.
            #[allow(dead_code)]
            #vis async fn link(
                &self,
                db: #private::orm::Db,
                purpose: ::balise::auth::Purpose,
            ) -> ::core::result::Result<::core::option::Option<::std::string::String>, #private::Error> {
                let id = #private::orm::Model::row_id(self);
                #private::auth::link(db, #private::FromParam::to_param(&id), purpose).await
            }

            /// The user a link was sent to, locked for an update, once: its token is spent.
            /// `400` (`AUTH0005`) for a link expired, spent, or replaced by a newer one.
            #[allow(dead_code)]
            #vis async fn redeem(
                db: #private::orm::Db,
                purpose: ::balise::auth::Purpose,
                token: &str,
            ) -> ::core::result::Result<#private::orm::Locked<#name>, #private::Error> {
                let id = #private::auth::redeem(db, purpose, token).await?;
                let id = <#private::orm::Id<#name> as #private::FromParam>::from_param(&id)
                    .ok_or_else(|| #private::auth::invalid_link())?;
                <#name as #private::orm::Read>::get(db, id).for_update().await
            }
        }

        #private::__register_config_check!(#check, #private::auth::link_requirements);
    }
}

/// Whether the field's `#[field(…)]` says `unique`.
fn declares_unique(field: &Field) -> bool {
    field
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("field"))
        .filter_map(|a| a.meta.require_list().ok())
        .any(|list| {
            list.tokens
                .clone()
                .into_iter()
                .any(|token| matches!(token, TokenTree::Ident(ident) if ident == "unique"))
        })
}

fn last_ident(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) => path.path.segments.last(),
        _ => None,
    }
}

fn is_type(ty: &Type, name: &str) -> bool {
    last_ident(ty).is_some_and(|segment| segment.ident == name && segment.arguments.is_none())
}

fn is_option_of(ty: &Type, inner: &str) -> bool {
    let Some(segment) = last_ident(ty).filter(|segment| segment.ident == "Option") else {
        return false;
    };
    match &segment.arguments {
        syn::PathArguments::AngleBracketed(args) => matches!(
            args.args.first(),
            Some(syn::GenericArgument::Type(ty)) if is_type(ty, inner)
        ),
        _ => false,
    }
}
