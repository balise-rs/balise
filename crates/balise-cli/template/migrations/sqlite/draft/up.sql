-- Draft migration, rewritten from the models by `balise dev` and `balise migrate`.
-- Only the data steps and the SQL written by hand are edited; `balise migrate freeze` makes it a migration.

-- generated
CREATE TABLE orders (
    id BLOB NOT NULL PRIMARY KEY,
    quantity INTEGER NOT NULL CONSTRAINT orders_quantity_check CHECK (quantity >= 1 AND quantity <= 100),
    unit_price_cents INTEGER NOT NULL CONSTRAINT orders_unit_price_cents_check CHECK (unit_price_cents >= 1),
    note TEXT CONSTRAINT orders_note_check CHECK (length(note) <= 500),
    contact TEXT NOT NULL CONSTRAINT orders_contact_check CHECK (length(contact) <= 254),
    status TEXT NOT NULL DEFAULT 'pending' CONSTRAINT orders_status_check CHECK (status IN ('pending', 'cancelled')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
