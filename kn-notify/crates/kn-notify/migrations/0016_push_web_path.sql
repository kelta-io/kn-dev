-- P6.14 R14: the path of the tenant's own web app a browser push opens, rendered from the push
-- template part `webPath`. The root when the template names none, or no path of the app.
ALTER TABLE notify.push_message
    ADD COLUMN web_path text NOT NULL DEFAULT '/'
        CHECK (octet_length(web_path) <= 1024 AND web_path LIKE '/%' AND web_path NOT LIKE '//%');
