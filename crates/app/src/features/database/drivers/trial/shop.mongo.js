// A made-up shop, for the trials of `drivers`: nothing here is of anybody.
const ids = (n) => Array.from({ length: n }, () => new ObjectId());
const customers = ids(500);
const products = ids(200);

db.customers.insertMany(customers.map((_id, n) => ({
    _id,
    name: n === 0 ? 'Zoë Ñandú 🦤' : `Customer ${n}`,
    ...(n === 1 ? { mail: null } : n === 2 ? { mail: '' } : n % 2 ? { mail: `c${n}@example.com` } : {}),
    since: new Date(Date.UTC(2020, 0, 1) + n * 3600e3 + 123),
    address: { city: 'Málaga', geo: { lat: 36.7 + n / 1000, lon: -4.4 } },
    likes: ['tea', 'coffee'].slice(0, n % 3),
})));
db.customers.createIndex({ mail: 1 }, { unique: true, partialFilterExpression: { mail: { $gt: '' } }, name: 'by_mail' });
db.customers.createIndex({ name: 1, since: -1 });
db.categories.insertMany([{ _id: 1, name: 'Tea' }, { _id: 2, name: 'Green', parent_id: 1 }]);
db.products.insertMany(products.map((_id, n) => ({
    _id,
    name: `Product ${n}`,
    category_id: 1 + (n % 2),
    price: NumberDecimal(n === 0 ? '12345678901234567890.12345678901234' : `${n}.10`),
    stock: n === 0 ? NumberLong('9007199254740993') : n,
    ratio: 1 / 3,
    picture: BinData(0, '/wD/AA=='),
    code: UUID('0f0e0d0c-0b0a-4908-8706-050403020100'),
    live: n % 2 === 0,
})));
db.orders.insertMany(Array.from({ length: 1000 }, (_, n) => ({
    customer: customers[n % 500],
    placed: new Date(Date.UTC(2026, 0, 1) + n * 3600e3),
    state: ['draft', 'paid', 'sent'][n % 3],
    lines: [
        { product_id: products[n % 200], amount: 1 + (n % 4), paid: NumberDecimal('9.99') },
        { product_id: products[(n + 1) % 200], amount: 1, paid: NumberDecimal('0.10') },
    ],
})));
for (const name of ['tags', 'brands', 'countries', 'coupons', 'payments', 'shipments', 'stocks', 'notes',
    'agents', 'segments', 'currencies', 'warehouses', 'refunds', 'carts', 'visits', 'reviews', 'returns',
    'prices', 'taxes', 'odd "name" ñ']) {
    db.getCollection(name).insertMany([{ name: 'a', n: 1 }, { name: null, n: 'two' }]);
}
db.createView('paid', 'orders', [{ $match: { state: 'paid' } }]);

for (let from = 0; from < 1000000; from += 50000) {
    db.events.insertMany(Array.from({ length: 50000 }, (_, n) => ({
        _id: from + n,
        at: new Date(Date.UTC(2020, 0, 1) + (from + n) * 60e3),
        kind: `kind ${n % 7}`,
        amount: (from + n) * 1.5,
        ...(n % 10 ? { note: n % 10 === 1 ? '' : `note ${n}` } : {}),
    })), { ordered: false });
}
for (const [name, many] of [['many300', 300], ['many1000', 1000]]) {
    const other = db.getSiblingDB(name);
    for (let n = 0; n < many; n++) other.createCollection(`t${n}`);
}

const admin = db.getSiblingDB('admin');
const read = ['trial', 'many300', 'many1000'].map((db) => ({ role: 'read', db }));
admin.createUser({ user: 'reader', pwd: 'Tr1al:re@der/Ñ', roles: read });
