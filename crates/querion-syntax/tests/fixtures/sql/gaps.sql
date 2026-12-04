CREATE PROCEDURE close_orders(IN cutoff int)
BEGIN
    DELETE FROM `orders` WHERE `total` < cutoff;
END;

SELECT 'still' AS colored FROM notes;

CREATE TRIGGER notes_touch AFTER UPDATE ON notes
BEGIN
    UPDATE notes SET done = TRUE WHERE id = 1;
END;
