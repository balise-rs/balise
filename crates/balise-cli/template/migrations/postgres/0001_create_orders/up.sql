-- Migration 0001_create_orders, frozen by `balise migrate freeze`: never edit it, databases have applied it.

-- generated
CREATE TABLE orders (
    id uuid PRIMARY KEY,
    quantity bigint NOT NULL CONSTRAINT orders_quantity_check CHECK (quantity >= 0),
    unit_price_cents bigint NOT NULL,
    note text,
    contact text NOT NULL,
    status text NOT NULL CONSTRAINT orders_status_check CHECK (status IN ('pending', 'cancelled')),
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL
);
