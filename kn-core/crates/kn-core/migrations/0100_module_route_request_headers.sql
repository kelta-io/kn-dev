-- Kelta Next core schema 0099 (kn-dev spec p5/14 C4): a module route's declared `requestHeaders`,
-- beside its derived route. The edge's route carries none (it passes end-to-end headers already):
-- core alone forwards them to the module, each when the request carries it once with a short,
-- visible ASCII value. Only the routes contributor writes it, from the checked file.
ALTER TABLE tenant_module_route ADD COLUMN request_headers text[] NOT NULL DEFAULT '{}'
    CHECK (cardinality(request_headers) <= 8);
