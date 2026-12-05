//! A list view that counts and sums a `HasMany`, as `docs/application.md` and the generated
//! `AGENTS.md` show it: the excerpt between the `docs` markers is kept word for word in the
//! docs by a test of `balise-cli`. In a test binary of its own: the models of a binary are
//! its tables.

use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;

#[derive(Model, Debug)]
#[model(public)]
pub struct Order {
    pub id: OrderId,
    pub note: Option<String>,
    pub lines: HasMany<OrderLine>,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct OrderLine {
    pub id: OrderLineId,
    pub order: BelongsTo<Order>,
    pub quantity: u32,
}

// docs: begin
// A display value: it counts the lines the query loaded, here the first 2 of each order.
#[derive(Output)]
#[output(from = Order)]
struct OrderSummary {
    id: OrderId,
    note: Option<String>,
    #[output(from = |order| order.lines.loaded().len() as u64)]
    line_count: u64,
    #[output(from = |order| order.lines.loaded().iter().map(|l| u64::from(l.quantity)).sum())]
    total_quantity: u64,
}

async fn display_counts(db: Db, page: PageParams) -> Result<Page<OrderSummary>> {
    let orders = Order::query().with(|o| o.lines.limit(2));
    Ok(orders.page(db, page).await?.map(OrderSummary::from))
}

// Exact: the closures read nothing, the handler sets the fields from the grouped query.
#[derive(Output)]
#[output(from = Order)]
struct OrderRow {
    id: OrderId,
    note: Option<String>,
    #[output(from = |_| 0)]
    line_count: u64,
    #[output(from = |_| 0)]
    total_quantity: u64,
}

async fn exact_counts(db: Db, page: PageParams) -> Result<Page<OrderRow>> {
    let page = Order::query().page(db, page).await?;
    let mut lines = OrderLine::query()
        .filter(|l| l.order.is_in(page.ids()))
        .unbounded("the lines of one page of orders")
        .all(db)
        .await?
        .group_by(|l| l.order.id());
    Ok(page.map(|order| {
        let lines = lines.take(order.id);
        let mut row = OrderRow::from(order);
        row.line_count = lines.len() as u64;
        row.total_quantity = lines.iter().map(|l| u64::from(l.quantity)).sum();
        row
    }))
}
// docs: end

#[tokio::test(flavor = "multi_thread")]
async fn a_list_counts_and_sums_the_lines_of_its_orders() {
    let path = std::env::temp_dir().join("balise-list-counts.sqlite3");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let db = test_database(Engine::Sqlite, &format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    let orders = Order::create_many(db, [1, 2].map(|_| NewOrder { note: None }))
        .await
        .unwrap();
    // Three lines for the first order, two for the second, each of quantity 2.
    let lines = (0..5).map(|i| NewOrderLine {
        order: orders[i % 2].id.into(),
        quantity: 2,
    });
    OrderLine::create_many(db, lines).await.unwrap();
    let params = || PageParams::from_query("per_page=10").unwrap();

    let display = display_counts(db, params()).await.unwrap();
    let display: Vec<_> = display
        .items
        .iter()
        .map(|o| (o.line_count, o.total_quantity))
        .collect();
    assert_eq!(
        display,
        [(2, 4), (2, 4)],
        "cut by the limit of the relation"
    );

    let exact = exact_counts(db, params()).await.unwrap();
    let exact: Vec<_> = exact
        .items
        .iter()
        .map(|o| (o.line_count, o.total_quantity))
        .collect();
    assert_eq!(exact, [(3, 6), (2, 4)]);
}
