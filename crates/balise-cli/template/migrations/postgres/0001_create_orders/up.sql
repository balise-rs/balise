-- Migration 0001_create_orders, frozen by `balise migrate freeze`: never edit it, databases have applied it.

-- generated
CREATE TABLE orders (
    id uuid PRIMARY KEY,
    quantity bigint NOT NULL CONSTRAINT orders_quantity_check CHECK (quantity >= 1 AND quantity <= 100),
    unit_price_cents bigint NOT NULL CONSTRAINT orders_unit_price_cents_check CHECK (unit_price_cents >= 1),
    note varchar(500),
    contact varchar(254) NOT NULL,
    status text NOT NULL DEFAULT 'pending' CONSTRAINT orders_status_check CHECK (status IN ('pending', 'cancelled')),
    created_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL
);
