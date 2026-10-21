-- Draft migration, rewritten from the models by `balise dev` and `balise migrate`.
-- Only the data steps and the SQL written by hand are edited; `balise migrate freeze` makes it a migration.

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
