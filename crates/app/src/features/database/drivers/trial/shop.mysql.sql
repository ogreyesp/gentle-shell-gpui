-- A made-up shop, for the trials of `drivers`: nothing here is of anybody.
-- MySQL asks it for a function that writes (MariaDB has it too).
SET GLOBAL log_bin_trust_function_creators = 1;
CREATE DATABASE trial CHARACTER SET utf8mb4;
CREATE DATABASE crm CHARACTER SET utf8mb4;

CREATE TABLE crm.agent (id int AUTO_INCREMENT PRIMARY KEY, name varchar(80) NOT NULL, boss int,
    CONSTRAINT agent_boss FOREIGN KEY (boss) REFERENCES crm.agent (id));
CREATE TABLE crm.segment (code varchar(10) PRIMARY KEY, title varchar(80) NOT NULL);
CREATE TABLE crm.customer (
    id bigint unsigned AUTO_INCREMENT PRIMARY KEY,
    name varchar(200) NOT NULL,
    mail varchar(200) UNIQUE COMMENT 'Nothing when it isn''t known; empty when they have none',
    channel enum('mail', 'phone', 'it''s, both') NOT NULL DEFAULT 'mail',
    likes set('tea', 'coffee'),
    agent_id int,
    born date,
    since timestamp(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6),
    extra json,
    KEY customer_by_name (name, since),
    CONSTRAINT customer_agent FOREIGN KEY (agent_id) REFERENCES crm.agent (id) ON DELETE SET NULL
) COMMENT 'Who buys: "people" & compañías';
CREATE TABLE crm.address (customer_id bigint unsigned, kind varchar(12), line varchar(200), place point,
    PRIMARY KEY (customer_id, kind), FOREIGN KEY (customer_id) REFERENCES crm.customer (id));
CREATE TABLE crm.customer_segment (customer_id bigint unsigned, segment varchar(10),
    PRIMARY KEY (customer_id, segment), FOREIGN KEY (customer_id) REFERENCES crm.customer (id),
    FOREIGN KEY (segment) REFERENCES crm.segment (code));
CREATE TABLE crm.note (id int AUTO_INCREMENT PRIMARY KEY, customer_id bigint unsigned, body text,
    FOREIGN KEY (customer_id) REFERENCES crm.customer (id));

USE trial;
CREATE TABLE country (iso char(2) PRIMARY KEY, name varchar(80) NOT NULL);
CREATE TABLE currency (code char(3) PRIMARY KEY, digits tinyint NOT NULL DEFAULT 2);
CREATE TABLE category (id int PRIMARY KEY, name varchar(80) NOT NULL, parent_id int,
    FOREIGN KEY (parent_id) REFERENCES category (id));
CREATE TABLE brand (id int PRIMARY KEY, name varchar(80), country char(2), FOREIGN KEY (country) REFERENCES country (iso));
CREATE TABLE product (
    id int PRIMARY KEY,
    name varchar(80) NOT NULL,
    category_id int NOT NULL,
    brand_id int,
    vat decimal(5, 2) NOT NULL DEFAULT 21,
    picture blob,
    code binary(4),
    flags bit(12) DEFAULT b'101',
    number int(6) unsigned zerofill,
    live boolean NOT NULL DEFAULT true,
    FOREIGN KEY (category_id) REFERENCES category (id),
    FOREIGN KEY (brand_id) REFERENCES brand (id)
);
CREATE TABLE variant (product_id int, sku varchar(20), grams float, ratio double,
    PRIMARY KEY (product_id, sku), FOREIGN KEY (product_id) REFERENCES product (id));
CREATE TABLE price (product_id int, sku varchar(20), currency char(3), amount decimal(38, 18) NOT NULL,
    PRIMARY KEY (product_id, sku, currency),
    CONSTRAINT price_variant FOREIGN KEY (product_id, sku) REFERENCES variant (product_id, sku),
    FOREIGN KEY (currency) REFERENCES currency (code));
CREATE TABLE tag (id int PRIMARY KEY, name varchar(80) UNIQUE);
CREATE TABLE product_tag (product_id int, tag_id int, PRIMARY KEY (product_id, tag_id),
    FOREIGN KEY (product_id) REFERENCES product (id), FOREIGN KEY (tag_id) REFERENCES tag (id));
CREATE TABLE warehouse (id int PRIMARY KEY, name varchar(80));
CREATE TABLE stock (warehouse_id int, product_id int, sku varchar(20), amount int NOT NULL,
    PRIMARY KEY (warehouse_id, product_id, sku), FOREIGN KEY (warehouse_id) REFERENCES warehouse (id),
    FOREIGN KEY (product_id, sku) REFERENCES variant (product_id, sku));
CREATE TABLE coupon (code varchar(20) PRIMARY KEY, off decimal(5, 2), until datetime(3));
CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint unsigned NOT NULL, coupon varchar(20),
    state enum('draft', 'paid', 'sent', 'año nuevo') NOT NULL DEFAULT 'draft', placed datetime NOT NULL,
    wait time(3), made year,
    CONSTRAINT order_customer FOREIGN KEY (customer_id) REFERENCES crm.customer (id),
    FOREIGN KEY (coupon) REFERENCES coupon (code));
CREATE TABLE order_line (order_id bigint, line smallint, product_id int NOT NULL, sku varchar(20) NOT NULL,
    amount int NOT NULL, paid decimal(12, 2) NOT NULL,
    whole decimal(20, 2) GENERATED ALWAYS AS (amount * paid) STORED,
    PRIMARY KEY (order_id, line), FOREIGN KEY (order_id) REFERENCES orders (id),
    FOREIGN KEY (product_id, sku) REFERENCES variant (product_id, sku));
CREATE TABLE payment (id int AUTO_INCREMENT PRIMARY KEY, order_id bigint, way varchar(10),
    FOREIGN KEY (order_id) REFERENCES orders (id));
CREATE TABLE shipment (id int AUTO_INCREMENT PRIMARY KEY, order_id bigint, cost decimal(10, 2),
    FOREIGN KEY (order_id) REFERENCES orders (id));
CREATE TABLE `odd ``name" ñ` (`select` varchar(20), `a;b` int, `MiX` varchar(20) DEFAULT 'it''s');
CREATE TABLE old_way (id int PRIMARY KEY, name varchar(20)) ENGINE = MyISAM;
CREATE TABLE event (id bigint PRIMARY KEY, at datetime NOT NULL, kind varchar(20) NOT NULL,
    amount decimal(20, 6) NOT NULL, note varchar(60));
CREATE VIEW order_total AS SELECT order_id, sum(whole) AS total FROM order_line GROUP BY order_id;

INSERT INTO crm.agent (name, boss) VALUES ('Eva', NULL), ('Luis', 1), ('Noa', 1);
INSERT INTO crm.segment VALUES ('vip', 'The best'), ('new', '新しい');
INSERT INTO crm.customer (id, name, mail, likes, agent_id, born, since, extra) VALUES
    (1, 'Zoë Ñandú 🦤', 'zoe@example.com', 'tea,coffee', 1, '1990-02-28', '2026-03-29 03:59:59.123456', '{"a": [1, 2.5, null], "ñ": "é"}'),
    (2, 'Nobody''s "mail"', NULL, NULL, NULL, NULL, '2000-01-01 00:00:00', '{}'),
    (3, 'Empty', '', '', 2, '1000-01-01', '2001-01-01 00:00:00', NULL);
CREATE TABLE crm.n (n int PRIMARY KEY);
INSERT INTO crm.n WITH RECURSIVE s AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM s WHERE n < 1000) SELECT n FROM s;
INSERT INTO crm.customer (id, name) SELECT n, concat('Customer ', n) FROM crm.n WHERE n BETWEEN 4 AND 500;
INSERT INTO crm.address SELECT id, 'home', concat('Street ', id), point(id, -0.5) FROM crm.customer;
INSERT INTO crm.customer_segment SELECT id, 'vip' FROM crm.customer WHERE id % 7 = 0;
INSERT INTO country VALUES ('ES', 'España'), ('JP', '日本'), ('MX', 'México');
INSERT INTO currency VALUES ('EUR', 2), ('JPY', 0);
INSERT INTO category VALUES (1, 'Tea', NULL), (2, 'Green', 1), (3, 'Black', 1), (4, 'Sencha', 2);
INSERT INTO brand VALUES (1, 'Asagiri', 'JP'), (2, 'Té y punto', 'ES');
INSERT INTO product (id, name, category_id, brand_id, picture, code, number)
    SELECT n, concat('Product ', n), 1 + n % 4, 1 + n % 2, repeat(x'ff00', n), x'00ff10', n FROM crm.n WHERE n <= 200;
INSERT INTO variant SELECT id, concat('S', id), 0.1, 1e0 / 3 FROM product;
INSERT INTO price VALUES (1, 'S1', 'EUR', 12345678901234567890.123456789012345678), (2, 'S2', 'EUR', 0.000000000000000001);
INSERT INTO tag VALUES (1, 'organic'), (2, NULL);
INSERT INTO product_tag SELECT id, 1 FROM product WHERE id % 3 = 0;
INSERT INTO warehouse VALUES (1, 'North');
INSERT INTO stock SELECT 1, product_id, sku, product_id FROM variant;
INSERT INTO coupon VALUES ('HI', 12.5, '2026-12-31 23:59:59.990');
INSERT INTO orders (id, customer_id, state, placed, wait, made)
    SELECT 9007199254740992 + n, 1 + n % 500, 1 + n % 4, '2026-01-01' + INTERVAL n HOUR, '-26:03:04.5', 2026 FROM crm.n;
INSERT INTO order_line (order_id, line, product_id, sku, amount, paid)
    SELECT id, 1, 1 + id % 200, concat('S', 1 + id % 200), 3, 9.99 FROM orders;
INSERT INTO payment (order_id, way) SELECT id, 'card' FROM orders LIMIT 500;
INSERT INTO shipment (order_id, cost) SELECT id, 1234.5 FROM orders LIMIT 100;
INSERT INTO `odd ``name" ñ` VALUES ('x', 1, NULL), ('', NULL, '');
INSERT INTO old_way VALUES (1, 'a');
INSERT INTO event SELECT (a.n - 1) * 1000 + b.n, '2020-01-01' + INTERVAL (a.n - 1) * 1000 + b.n MINUTE,
    concat('kind ', b.n % 7), ((a.n - 1) * 1000 + b.n) * 1.000001,
    CASE b.n % 10 WHEN 0 THEN NULL WHEN 1 THEN '' ELSE concat('note ', md5(b.n)) END FROM crm.n a, crm.n b;

CREATE DATABASE many300;
CREATE DATABASE many1000;
DELIMITER //
CREATE PROCEDURE crm.many(place varchar(20), many int)
BEGIN
    DECLARE n int DEFAULT 0;
    WHILE n < many DO
        SET @made = concat('CREATE TABLE ', place, '.t', n, ' (id int PRIMARY KEY, name varchar(50) NOT NULL, ',
            'other int, amount decimal(12, 2) DEFAULT 0, state enum(''a'', ''b''), at datetime, body json, ',
            'live boolean, code varchar(20) UNIQUE, a text, FOREIGN KEY (other) REFERENCES ', place, '.t', n DIV 2, ' (id))');
        PREPARE one FROM @made;
        EXECUTE one;
        SET n = n + 1;
    END WHILE;
END //
CREATE FUNCTION crm.sly() RETURNS int MODIFIES SQL DATA
BEGIN
    INSERT INTO trial.tag VALUES (99, 'sly');
    RETURN 1;
END //
CREATE PROCEDURE crm.sly_too() DELETE FROM trial.tag //
DELIMITER ;
CALL crm.many('many300', 300);
CALL crm.many('many1000', 1000);

CREATE USER 'admin'@'%' IDENTIFIED BY 'Tr1al:adm@n/Ñ';
GRANT ALL ON *.* TO 'admin'@'%' WITH GRANT OPTION;
CREATE USER 'reader'@'%' IDENTIFIED BY 'Tr1al:re@der/Ñ';
GRANT SELECT, SHOW VIEW ON trial.* TO 'reader'@'%';
GRANT SELECT, SHOW VIEW, EXECUTE ON crm.* TO 'reader'@'%';
