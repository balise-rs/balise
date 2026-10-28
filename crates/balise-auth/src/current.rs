//! The signed-in user of a request, as handlers take it: `user: CurrentUser`.

use balise_core::error::Error;
use balise_core::error_codes::AUTH0004;
use balise_core::extract::FromParam;
use balise_core::handler::{FromRequest, Request};
use balise_orm::{Id, Model};

use crate::session::SessionUser;

/// The signed-in user of the request, by id: a handler parameter, `user: CurrentUser`. A
/// request without a session, or with one that ended, is answered `401` (`AUTH0004`) before
/// the handler runs.
///
/// ```ignore
/// #[get("/auth/me")]
/// async fn me(user: CurrentUser, db: Db) -> Result<CurrentUserView> {
///     let user = User::get(db, user.id).await?;
///     Ok(CurrentUserView::from(user))
/// }
/// ```
///
/// `CurrentUser` is written next to the user model by `#[auth::user]`, for its model:
/// `use crate::users::CurrentUser;`.
#[doc(alias("current_user", "signed_in", "logged_in", "authenticated", "whoami"))]
pub struct Current<U: Model> {
    pub id: Id<U>,
}

impl<U: Model> Clone for Current<U> {
    fn clone(&self) -> Current<U> {
        *self
    }
}

impl<U: Model> Copy for Current<U> {}

impl<U: Model> std::fmt::Debug for Current<U> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurrentUser")
            .field("id", &self.id.to_param())
            .finish()
    }
}

impl<U: Model> FromRequest for Current<U> {
    async fn from_request(request: &mut Request) -> Result<Current<U>, Error> {
        let SessionUser(user) = SessionUser::from_request(request).await?;
        // A session of another model's users is none of this one's.
        match user.as_deref().and_then(Id::<U>::from_param) {
            Some(id) => Ok(Current { id }),
            None => Err(Error::coded(401, AUTH0004, &[])),
        }
    }
}

#[cfg(feature = "dev")]
impl<U: Model> balise_core::describe::DescribeParam for Current<U> {
    fn describe(route: &mut balise_core::describe::RouteBuilder) {
        use balise_core::error_codes::DB0019;
        route.param(balise_core::describe::Place::Service, "CurrentUser", None);
        route.raises(401, AUTH0004, "CurrentUser");
        route.raises(503, DB0019, "CurrentUser");
    }
}
