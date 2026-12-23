//! What the derives and the route attributes describe, for `balise introspect` and the
//! generated client: the types the compiler resolves, their fields and rules, each route's
//! parameters, responses and errors.

use balise::__private::describe::{self, Absent, Place, Type, Types};
use balise::__private::{Answers, Route, routes};
use balise::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Kind {
    Small,
    Large,
}

#[derive(Input)]
pub struct CreateItem {
    #[input(length(min = 1, max = 80))]
    pub name: String,
    #[input(default = 2, min = 1)]
    pub count: u32,
    pub kind: Option<Kind>,
    #[input(one_of("a", "b"))]
    pub tag: Patch<String>,
    #[input(secret)]
    pub token: String,
}

#[derive(Input)]
pub struct Upload {
    #[input(max_size = "1MB", types("image/png"))]
    pub picture: File,
}

#[derive(Output)]
pub struct ItemView {
    pub name: String,
    pub kind: Kind,
    pub children: Vec<ItemView>,
}

#[derive(AppError)]
pub enum ItemError {
    #[error(
        status = 409,
        code = "ITM0001",
        message = "This name is taken",
        fix = "Pick another name."
    )]
    Taken,
}

#[post("/shops/{shop_id}/items")]
async fn create(shop_id: Path<u32>, input: Body<CreateItem>) -> Result<Created<ItemView>> {
    if input.name == "taken" {
        return Err(ItemError::Taken.into());
    }
    let _ = shop_id;
    Ok(Created(ItemView {
        name: input.name,
        kind: Kind::Large,
        children: Vec::new(),
    }))
}

#[post("/shops/{shop_id}/items/batch")]
async fn create_batch(shop_id: Path<u32>) -> Result<Created<Vec<ItemView>>> {
    let _ = shop_id;
    Ok(Created(Vec::new()))
}

#[post("/uploads")]
async fn upload(input: Body<Upload>) -> NoContent {
    let _ = input.picture;
    NoContent
}

fn route(function: &str) -> &'static Route {
    routes().iter().find(|r| r.function == function).unwrap()
}

#[test]
fn a_route_is_described_with_its_parameters_responses_and_errors() {
    let mut types = Types::default();
    let create = describe::route(route("create"), &mut types).unwrap();
    let params: Vec<(Place, &str, String)> = create
        .params
        .iter()
        .map(|p| (p.place, p.name.as_str(), p.ty.as_ref().unwrap().rust()))
        .collect();
    assert_eq!(
        params,
        [
            (Place::Path, "shop_id", "u32".into()),
            (Place::Body, "", "CreateItem".into()),
        ]
    );
    assert_eq!(create.answers[0].status, 201);
    assert_eq!(create.answers[0].ty.as_ref().unwrap().rust(), "ItemView");
    let errors: Vec<(u16, &str, &str)> = create
        .errors
        .iter()
        .map(|e| (e.status, e.code.code(), e.by.as_str()))
        .collect();
    // `Kind::Large` is named too, and is no error.
    assert!(
        errors.contains(&(404, "HTTP0010", "Path<u32>")),
        "{errors:?}"
    );
    assert!(errors.contains(&(422, "VAL0001", "Body<CreateItem>")));
    let raised = errors.iter().find(|e| e.1 == "ITM0001").unwrap();
    assert_eq!(raised.0, 409);
    assert!(raised.2.starts_with("crates/balise/tests/descriptions.rs:"));
    assert_eq!(errors.iter().filter(|e| e.2.contains(".rs:")).count(), 1);

    let upload = describe::route(route("upload"), &mut types).unwrap();
    assert!(upload.params[0].multipart);
    assert_eq!(upload.answers[0].status, 204);
    assert!(upload.answers[0].ty.is_none());
    assert!(upload.errors.iter().any(|e| e.code.code() == "FILE0002"));
}

#[test]
fn a_created_list_is_described_as_a_201_list() {
    let mut types = Types::default();
    let route = route("create_batch");
    let described = describe::route(route, &mut types).unwrap();
    assert_eq!(described.answers.len(), 1);
    assert_eq!(described.answers[0].status, 201);
    assert_eq!(
        described.answers[0].ty.as_ref().unwrap().rust(),
        "Vec<ItemView>"
    );
    assert_eq!((route.answers)(), Answers::List);
}

#[test]
fn types_are_described_with_their_fields_and_rules() {
    let mut types = Types::default();
    for function in ["create", "upload"] {
        describe::route(route(function), &mut types);
    }
    let named = |name: &str| {
        types
            .named()
            .iter()
            .find(|t| describe::name_of(t.declared.path) == name)
            .unwrap()
    };
    let item = named("CreateItem");
    assert_eq!(item.declared.path, "descriptions::CreateItem");
    let (model, fields) = item.input.as_ref().unwrap();
    assert_eq!(*model, None);
    let field = |name: &str| fields.iter().find(|f| f.name == name).unwrap();
    assert_eq!(field("name").rules.len(), 1);
    assert_eq!(field("name").absent, Absent::Required);
    assert_eq!(
        (field("count").absent, field("count").default),
        (Absent::Default, Some("2"))
    );
    assert_eq!(field("kind").absent, Absent::Null);
    assert_eq!(field("kind").ty.rust(), "Option<Kind>");
    assert_eq!(
        (field("tag").absent, field("tag").one_of),
        (Absent::Unchanged, &["a", "b"][..])
    );
    assert!(field("token").secret);

    let upload = named("Upload");
    let picture = &upload.input.as_ref().unwrap().1[0];
    assert_eq!(picture.ty, Type::File);
    assert_eq!(picture.file.unwrap().max_size, 1 << 20);

    // A type that holds itself is described once.
    let view = named("ItemView");
    let fields = &view.output.as_ref().unwrap().1;
    assert_eq!(fields[2].ty.rust(), "Vec<ItemView>");
    assert_eq!(named("Kind").values, Some(&["small", "large"][..]));
}
