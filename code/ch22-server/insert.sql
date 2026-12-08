\set v random(1, 1000000)
INSERT INTO hits (client, v) VALUES (:client_id, :v);
