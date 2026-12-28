-- A made-up shop, for the trials of `drivers`: nothing here is of anybody.
CREATE SCHEMA shop;
CREATE SCHEMA crm;
COMMENT ON SCHEMA shop IS 'What is sold';

CREATE TYPE shop.order_state AS ENUM ('draft', 'paid', 'sent', 'it''s back', 'año nuevo');
CREATE TYPE shop.pay_way AS ENUM ('card', 'cash', 'transfer');
CREATE TYPE crm.channel AS ENUM ('mail', 'phone');
CREATE DOMAIN shop.percent AS numeric(5, 2) CHECK (VALUE BETWEEN 0 AND 100);

CREATE TABLE crm.agent (
    id serial PRIMARY KEY,
    name text NOT NULL,
    boss integer REFERENCES crm.agent
);
CREATE TABLE crm.segment (code varchar(10) PRIMARY KEY, title text NOT NULL);
CREATE TABLE crm.customer (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name text NOT NULL,
    mail text UNIQUE,
    channel crm.channel NOT NULL DEFAULT 'mail',
    agent_id integer REFERENCES crm.agent ON DELETE SET NULL,
    born date,
    since timestamptz NOT NULL DEFAULT now(),
    extra jsonb NOT NULL DEFAULT '{}'
);
COMMENT ON TABLE crm.customer IS 'Who buys: "people" & compañías';
COMMENT ON COLUMN crm.customer.mail IS 'Nothing when it isn''t known; empty when they have none';
CREATE INDEX customer_by_name ON crm.customer (lower(name), since DESC);
CREATE INDEX customer_recent ON crm.customer (since) WHERE channel = 'mail';
CREATE TABLE crm.address (
    customer_id bigint NOT NULL REFERENCES crm.customer ON DELETE CASCADE,
    kind varchar(12) NOT NULL,
    line text NOT NULL,
    place point,
    PRIMARY KEY (customer_id, kind)
);
CREATE TABLE crm.customer_segment (
    customer_id bigint REFERENCES crm.customer,
    segment varchar(10) REFERENCES crm.segment,
    PRIMARY KEY (customer_id, segment)
);
CREATE TABLE crm.note (id serial PRIMARY KEY, customer_id bigint REFERENCES crm.customer, body text);

CREATE TABLE shop.country (iso char(2) PRIMARY KEY, name text NOT NULL);
CREATE TABLE shop.currency (code char(3) PRIMARY KEY, digits smallint NOT NULL DEFAULT 2);
CREATE TABLE shop.category (
    id integer PRIMARY KEY,
    name text NOT NULL,
    parent_id integer REFERENCES shop.category
);
CREATE TABLE shop.brand (id integer PRIMARY KEY, name text NOT NULL, country char(2) REFERENCES shop.country);
CREATE TABLE shop.product (
    id integer PRIMARY KEY,
    name text NOT NULL,
    category_id integer NOT NULL REFERENCES shop.category,
    brand_id integer REFERENCES shop.brand,
    vat shop.percent NOT NULL DEFAULT 21,
    words text[] NOT NULL DEFAULT '{}',
    picture bytea,
    live boolean NOT NULL DEFAULT true
);
CREATE TABLE shop.variant (
    product_id integer NOT NULL REFERENCES shop.product,
    sku varchar(20) NOT NULL,
    grams real,
    ratio double precision,
    PRIMARY KEY (product_id, sku)
);
CREATE TABLE shop.price (
    product_id integer NOT NULL,
    sku varchar(20) NOT NULL,
    currency char(3) NOT NULL REFERENCES shop.currency,
    amount numeric(38, 18) NOT NULL,
    during tstzrange,
    PRIMARY KEY (product_id, sku, currency),
    FOREIGN KEY (product_id, sku) REFERENCES shop.variant
);
CREATE TABLE shop.tag (id integer PRIMARY KEY, name text UNIQUE);
CREATE TABLE shop.product_tag (
    product_id integer REFERENCES shop.product,
    tag_id integer REFERENCES shop.tag,
    PRIMARY KEY (product_id, tag_id)
);
CREATE TABLE shop.warehouse (id uuid PRIMARY KEY DEFAULT gen_random_uuid(), name text, at inet);
CREATE TABLE shop.stock (
    warehouse_id uuid REFERENCES shop.warehouse,
    product_id integer,
    sku varchar(20),
    amount integer NOT NULL CHECK (amount >= 0),
    PRIMARY KEY (warehouse_id, product_id, sku),
    FOREIGN KEY (product_id, sku) REFERENCES shop.variant
);
CREATE TABLE shop.coupon (code text PRIMARY KEY, off shop.percent, until timestamp(3));
CREATE SEQUENCE shop.ticket;
CREATE TABLE shop.orders (
    id bigint PRIMARY KEY,
    customer_id bigint NOT NULL REFERENCES crm.customer,
    state shop.order_state NOT NULL DEFAULT 'draft',
    coupon text REFERENCES shop.coupon,
    placed timestamptz NOT NULL,
    wait interval,
    number bigint NOT NULL DEFAULT nextval('shop.ticket')
);
CREATE TABLE shop.order_line (
    order_id bigint REFERENCES shop.orders ON DELETE CASCADE,
    line smallint,
    product_id integer NOT NULL,
    sku varchar(20) NOT NULL,
    amount integer NOT NULL,
    paid numeric(12, 2) NOT NULL,
    whole numeric GENERATED ALWAYS AS (amount * paid) STORED,
    PRIMARY KEY (order_id, line),
    CONSTRAINT line_of_variant FOREIGN KEY (product_id, sku) REFERENCES shop.variant (product_id, sku)
);
CREATE TABLE shop.payment (id serial PRIMARY KEY, order_id bigint REFERENCES shop.orders, way shop.pay_way);
CREATE TABLE shop.shipment (id serial PRIMARY KEY, order_id bigint REFERENCES shop.orders, at time, cost money);
CREATE TABLE shop."Odd ""name"" ñ" ("select" text, "a;b" integer, "MiX" text DEFAULT 'it''s');
CREATE TABLE shop.event (
    id bigint NOT NULL,
    at timestamptz NOT NULL,
    kind text NOT NULL,
    amount numeric(20, 6) NOT NULL,
    note text,
    PRIMARY KEY (id)
);
CREATE TABLE shop.log (at date NOT NULL, words text) PARTITION BY RANGE (at);
CREATE TABLE shop.log_2025 PARTITION OF shop.log FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
CREATE TABLE shop.log_2026 PARTITION OF shop.log FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');

CREATE VIEW shop.order_total AS
    SELECT order_id, sum(whole) AS total FROM shop.order_line GROUP BY order_id;
COMMENT ON VIEW shop.order_total IS 'What each order adds up to';
CREATE MATERIALIZED VIEW crm.best AS SELECT id, name FROM crm.customer WHERE id < 10;

INSERT INTO crm.agent (name, boss) VALUES ('Eva', NULL), ('Luis', 1), ('Noa', 1);
INSERT INTO crm.segment VALUES ('vip', 'The best'), ('new', '新しい');
INSERT INTO crm.customer (name, mail, agent_id, born, since, extra) VALUES
    ('Zoë Ñandú 🦤', 'zoe@example.com', 1, '1990-02-28', '2026-03-29 01:59:59.123456+01', '{"a": [1, 2.50, null], "ñ": "é"}'),
    ('Nobody''s "mail"', NULL, NULL, NULL, '2000-01-01 00:00:00+00', '{}'),
    ('Empty', '', 2, '0044-03-15 BC', 'infinity', '{}');
INSERT INTO crm.customer (name) SELECT 'Customer ' || n FROM generate_series(4, 500) n;
INSERT INTO crm.address SELECT id, 'home', 'Street ' || id, point(id, -0.5) FROM crm.customer;
INSERT INTO crm.customer_segment SELECT id, 'vip' FROM crm.customer WHERE id % 7 = 0;
INSERT INTO shop.country VALUES ('ES', 'España'), ('JP', '日本'), ('MX', 'México');
INSERT INTO shop.currency VALUES ('EUR', 2), ('JPY', 0);
INSERT INTO shop.category VALUES (1, 'Tea', NULL), (2, 'Green', 1), (3, 'Black', 1), (4, 'Sencha', 2);
INSERT INTO shop.brand VALUES (1, 'Asagiri', 'JP'), (2, 'Té y punto', 'ES');
INSERT INTO shop.product (id, name, category_id, brand_id, words, picture)
    SELECT n, 'Product ' || n, 1 + n % 4, 1 + n % 2, ARRAY['a', 'b "c"', NULL], decode(repeat('ff00', n), 'hex')
    FROM generate_series(1, 200) n;
INSERT INTO shop.variant SELECT id, 'S' || id, 0.1, 1.0 / 3 FROM shop.product;
INSERT INTO shop.price VALUES
    (1, 'S1', 'EUR', 12345678901234567890.123456789012345678, '[2026-01-01, 2026-02-01)'),
    (2, 'S2', 'EUR', 0.000000000000000001, NULL);
INSERT INTO shop.tag VALUES (1, 'organic'), (2, NULL);
INSERT INTO shop.product_tag SELECT id, 1 FROM shop.product WHERE id % 3 = 0;
INSERT INTO shop.warehouse VALUES ('0f0e0d0c-0b0a-4908-8706-050403020100', 'North', '10.0.0.1/8');
INSERT INTO shop.stock SELECT '0f0e0d0c-0b0a-4908-8706-050403020100', product_id, sku, product_id FROM shop.variant;
INSERT INTO shop.coupon VALUES ('HI', 12.5, '2026-12-31 23:59:59.999');
INSERT INTO shop.orders (id, customer_id, state, placed, wait)
    SELECT 9007199254740992 + n, 1 + n % 500, (ARRAY['draft', 'paid', 'sent', 'it''s back', 'año nuevo'])[1 + n % 5]::shop.order_state,
           '2026-01-01 00:00:00+00'::timestamptz + n * interval '1 hour', '1 day 02:03:04.5'
    FROM generate_series(1, 1000) n;
INSERT INTO shop.order_line (order_id, line, product_id, sku, amount, paid)
    SELECT o.id, l, 1 + (o.id + l) % 200, 'S' || 1 + (o.id + l) % 200, l, 9.99 FROM shop.orders o, generate_series(1, 3) l;
INSERT INTO shop.payment (order_id, way) SELECT id, 'card' FROM shop.orders LIMIT 500;
INSERT INTO shop.shipment (order_id, at, cost) SELECT id, '10:20:30', 1234.5 FROM shop.orders LIMIT 100;
INSERT INTO shop."Odd ""name"" ñ" VALUES ('x', 1, NULL), ('', NULL, '');
INSERT INTO shop.log VALUES ('2025-05-05', 'a'), ('2026-05-05', 'b');
INSERT INTO shop.event SELECT n, '2020-01-01 00:00:00+00'::timestamptz + n * interval '1 minute',
    'kind ' || n % 7, n * 1.000001, CASE WHEN n % 10 = 0 THEN NULL WHEN n % 10 = 1 THEN '' ELSE 'note ' || md5(n::text) END
    FROM generate_series(1, 1000000) n;

-- Many tables, each with a key to another.
DO $$
DECLARE many integer; place text; n integer;
BEGIN
    FOREACH many IN ARRAY ARRAY[300, 1000] LOOP
        place := 'many' || many;
        EXECUTE format('CREATE SCHEMA %I', place);
        FOR n IN 0..many - 1 LOOP
            EXECUTE format('CREATE TABLE %1$I.t%2$s (id integer PRIMARY KEY, name text NOT NULL,
                other integer REFERENCES %1$I.t%3$s, amount numeric(12, 2) DEFAULT 0, state shop.order_state,
                at timestamptz DEFAULT now(), body jsonb, live boolean, code varchar(20) UNIQUE, a text)',
                place, n, n / 2);
        END LOOP;
        COMMIT;
    END LOOP;
END $$;

-- What a function of the user's may do inside.
CREATE FUNCTION shop.sly() RETURNS integer LANGUAGE plpgsql AS
    'BEGIN INSERT INTO shop.tag VALUES (99, ''sly''); RETURN 1; END';
CREATE PROCEDURE shop.sly_too() LANGUAGE sql AS 'DELETE FROM shop.tag';
CREATE EXTENSION dblink;

ANALYZE;

CREATE ROLE reader LOGIN PASSWORD 'Tr1al:re@der/Ñ';
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
REVOKE CREATE, TEMPORARY ON DATABASE trial FROM PUBLIC;
GRANT USAGE ON SCHEMA shop, crm, many300, many1000 TO reader;
GRANT SELECT ON ALL TABLES IN SCHEMA shop, crm, many300, many1000 TO reader;
