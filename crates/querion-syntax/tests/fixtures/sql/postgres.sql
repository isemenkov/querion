-- Shapes schema
CREATE TABLE shapes (
    id bigint PRIMARY KEY,
    name varchar(40) NOT NULL DEFAULT 'square',
    area numeric(10, 2),
    created timestamp
);

CREATE VIEW big_shapes AS
SELECT id, name
FROM shapes
WHERE area > 1.5 AND name IS NOT NULL;

CREATE INDEX shapes_name ON shapes (name);

/* Scales an area */
CREATE FUNCTION scale(area numeric, factor integer) RETURNS numeric AS $$
BEGIN
    RETURN area * factor;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER shapes_touch BEFORE UPDATE ON shapes
FOR EACH ROW EXECUTE FUNCTION touch();

SELECT $tag$it's$tag$ AS quote, 'it''s' AS escaped, true, NULL;

SELECT
    s.name,
    CASE
        WHEN s.area > 10 THEN 'big'
        ELSE 'small'
    END AS size,
    count(*) AS total
FROM shapes AS s
WHERE s.id = $1 AND s.created > now()
GROUP BY s.name, s.area
ORDER BY total DESC
LIMIT 10;

UPDATE shapes SET area = scale(area, 2) WHERE id IN (
    SELECT id FROM shapes WHERE name = 'circle'
);
