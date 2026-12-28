// Made-up databases for the tests, here and in `crates/app`, which takes this
// file too: whoever does brings `Catalog` and the rest in.

fn id(schema: &str, name: &str) -> TableId {
    TableId {
        schema: schema.into(),
        name: name.into(),
    }
}

pub fn field(name: &str, written: &str, nullable: bool) -> Field {
    Field {
        name: name.into(),
        written: written.into(),
        kind: Kind::Text,
        nullable,
        default: None,
        comment: None,
        values: Vec::new(),
        presence: None,
    }
}

/// A table written as `id! | user_id! > users.id | note`: `!` isn't null, and
/// what is after `>` is where it points, with its schema when it is another.
/// The first column is the key.
pub fn table(schema: &str, name: &str, columns: &str) -> TableInfo {
    let mut info = TableInfo {
        id: id(schema, name),
        rows: Some(name.len() as u64 * 1_000),
        ..TableInfo::default()
    };
    for column in columns.split('|').map(str::trim) {
        let (column, to) = match column.split_once('>') {
            Some((column, to)) => (column.trim(), Some(to.trim())),
            None => (column, None),
        };
        let nullable = !column.ends_with('!');
        let column = column.trim_end_matches('!');
        let written = match column {
            c if c == "id" || c.ends_with("_id") => "bigint",
            c if c.ends_with("_at") => "timestamp with time zone",
            c if c.ends_with("_total") || c == "price" => "numeric(12,2)",
            _ => "character varying(120)",
        };
        info.fields.push(field(column, written, nullable));
        let Some(to) = to else { continue };
        let parts: Vec<&str> = to.split('.').collect();
        let (to, target) = match parts[..] {
            [schema, table, column] => (id(schema, table), column),
            [table, column] => (id(schema, table), column),
            _ => panic!("{to}"),
        };
        info.foreign.push(ForeignKey {
            name: format!("{name}_{column}_fkey"),
            columns: vec![column.into()],
            to,
            to_columns: vec![target.into()],
            guessed: false,
        });
    }
    info.primary = vec![info.fields[0].name.clone()];
    info
}

pub fn catalog(engine: Engine, mut tables: Vec<TableInfo>) -> Catalog {
    tables.sort_by(|a, b| a.id.cmp(&b.id));
    Catalog {
        engine,
        version: "PostgreSQL 17.2".into(),
        tables,
        could_write: false,
    }
}

/// A shop of 25 tables in two schemas: one that points to itself, a key of
/// two columns, one-to-one, between schemas, and three alone.
pub fn shop() -> Catalog {
    let mut tables: Vec<TableInfo> = [
        ("users", "id! | email! | name | country_id > countries.id | created_at!"),
        ("countries", "id! | code! | name!"),
        ("addresses", "id! | user_id! > users.id | country_id! > countries.id | street! | city | zip"),
        ("profiles", "user_id! > users.id | bio | avatar | born_at"),
        ("categories", "id! | parent_id > categories.id | name!"),
        ("brands", "id! | name! | country_id > countries.id"),
        ("products", "id! | category_id! > categories.id | brand_id > brands.id | name! | price! | description | created_at!"),
        ("variants", "id! | product_id! > products.id | sku! | color | size | price"),
        ("images", "id! | product_id! > products.id | url! | position"),
        ("tags", "id! | name!"),
        ("product_tags", "product_id! > products.id | tag_id! > tags.id"),
        ("warehouses", "id! | address_id > addresses.id | name!"),
        ("stock", "variant_id! > variants.id | warehouse_id! > warehouses.id | units! | updated_at"),
        ("orders", "id! | user_id! > users.id | address_id > addresses.id | coupon_id > coupons.id | status! | order_total! | placed_at!"),
        ("coupons", "id! | code! | percent!"),
        ("order_items", "order_id! > orders.id | line! | variant_id! > variants.id | units! | price!"),
        ("shipments", "id! | order_id! > orders.id | warehouse_id > warehouses.id | sent_at | carrier"),
        ("shipment_items", "id! | shipment_id! > shipments.id | order_id! | line! | units!"),
        ("reviews", "id! | user_id! > users.id | product_id! > products.id | stars! | text"),
        ("settings", "id! | name! | value"),
        ("migrations", "id! | name! | ran_at!"),
    ]
    .map(|(name, columns)| table("public", name, columns))
    .into();
    tables.extend(
        [
            (
                "invoices",
                "id! | order_id! > public.orders.id | number! | invoice_total! | issued_at!",
            ),
            (
                "payments",
                "id! | invoice_id! > invoices.id | method! | paid_total! | paid_at",
            ),
            (
                "refunds",
                "id! | payment_id! > payments.id | refund_total! | reason",
            ),
            ("rates", "id! | name! | percent!"),
        ]
        .map(|(name, columns)| table("billing", name, columns)),
    );
    for info in &mut tables {
        match info.id.name.as_str() {
            "order_items" => info.primary = vec!["order_id".into(), "line".into()],
            "product_tags" => info.primary = vec!["product_id".into(), "tag_id".into()],
            "stock" => info.primary = vec!["variant_id".into(), "warehouse_id".into()],
            "shipment_items" => info.foreign.push(ForeignKey {
                name: "shipment_items_line_fkey".into(),
                columns: vec!["order_id".into(), "line".into()],
                to: id("public", "order_items"),
                to_columns: vec!["order_id".into(), "line".into()],
                guessed: false,
            }),
            "users" => {
                info.comment = Some("Quien compra en la tienda".into());
                info.fields[1].comment = Some("Con él entra".into());
                info.indexes.push(Index {
                    name: "users_email_key".into(),
                    columns: vec!["email".into()],
                    unique: true,
                });
            }
            "orders" => {
                info.fields[4].values = ["new", "paid", "sent"].map(String::from).into();
                info.fields[4].default = Some("'new'".into());
            }
            _ => {}
        }
    }
    catalog(Engine::Postgres, tables)
}

/// `count` tables in `schemas` schemas with `relations` relations, those of
/// a few hubs and of near ones; always the same.
pub fn many(count: usize, relations: usize, schemas: usize) -> Catalog {
    let schema = |i: usize| match schemas {
        1 => "public".to_string(),
        _ => format!("area_{}", i * schemas / count),
    };
    let name = |i: usize| {
        const WORDS: [&str; 12] = [
            "account", "invoice", "session", "report", "customer", "delivery", "contract",
            "employee", "message", "ticket", "campaign", "document",
        ];
        const ENDS: [&str; 5] = [
            "",
            "_lines",
            "_history",
            "_settings",
            "_by_region_and_month",
        ];
        format!("{}{}_{i}", WORDS[i % 12], ENDS[i / 12 % 5])
    };
    let mut tables: Vec<TableInfo> = (0..count)
        .map(|i| {
            let mut columns = String::from("id!");
            for extra in 0..4 + i * 7 % 13 {
                columns += &format!(" | column_{extra}{}", if extra % 3 == 0 { "!" } else { "" });
            }
            table(&schema(i), &name(i), &columns)
        })
        .collect();
    // An own mix of the bits: the same each time.
    let mut seed = 0x9e37_79b9_u64;
    let mut next = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    // One table of ten stays alone.
    let joined = count * 9 / 10;
    for r in 0..relations {
        let from = if r < joined { r } else { next(joined) };
        let to = match next(4) {
            0 => next(8.min(joined)) * (joined / 8).max(1) % joined,
            _ => (from + joined - 1 - next(12.min(joined - 1))) % joined,
        };
        let column = format!("ref_{r}_id");
        let target = tables[to].id.clone();
        let info = &mut tables[from];
        info.fields.insert(1, field(&column, "bigint", r % 3 == 0));
        info.foreign.push(ForeignKey {
            name: format!("{}_{column}_fkey", info.id.name),
            columns: vec![column],
            to: target,
            to_columns: vec!["id".into()],
            guessed: false,
        });
    }
    catalog(Engine::Postgres, tables)
}

/// Collections whose relations are only guesses; the fields of one of them
/// aren't known yet.
pub fn collections() -> Catalog {
    let mut tables: Vec<TableInfo> = [
        ("customers", "_id! | name | address.city"),
        ("purchases", "_id! | customer_id > customers._id | total"),
        ("events", "_id! | purchase_id > purchases._id"),
        ("logs", "_id!"),
    ]
    .map(|(name, columns)| table("", name, columns))
    .into();
    for info in &mut tables {
        info.kind = TableKind::Collection;
        for key in &mut info.foreign {
            key.guessed = true;
        }
        if info.id.name == "logs" {
            info.fields.clear();
            info.primary.clear();
        }
    }
    catalog(Engine::Mongo, tables)
}
