-- Orders schema
CREATE TABLE IF NOT EXISTS `orders` (
    `id` int unsigned NOT NULL AUTO_INCREMENT,
    `total` decimal(10, 2) DEFAULT 0,
    `note` text,
    PRIMARY KEY (`id`)
) ENGINE=InnoDB;

CREATE INDEX `orders_total` ON `orders` (`total`);

INSERT INTO `orders` (`id`, `total`) VALUES (1, 9.5), (2, 20);

SELECT `id`, sum(`total`) AS `sum`
FROM `orders`
WHERE `id` > ? AND `note` LIKE "%rush%"
GROUP BY `id`
LIMIT 5 OFFSET 10;
