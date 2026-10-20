-- Migration 0001_create_orders, frozen by `balise migrate freeze`: never edit it, databases have applied it.

-- generated
CREATE TABLE orders (
    id BLOB NOT NULL PRIMARY KEY,
    quantity INTEGER NOT NULL CONSTRAINT orders_quantity_check CHECK (quantity >= 0),
    unit_price_cents INTEGER NOT NULL,
    note TEXT,
    contact TEXT NOT NULL,
    status TEXT NOT NULL CONSTRAINT orders_status_check CHECK (status IN ('pending', 'cancelled')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
