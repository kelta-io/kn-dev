-- Kelta Next core schema 0200 (kn-dev spec p5/01 C22, C25): whether a module route declares
-- `principal: true`, beside its derived route. The edge's route never carries it: core alone reads
-- it, from the row it reads for each route call, to send the install's acting principal token
-- beside the caller's delegated token. Only the routes contributor writes it, from the checked file.
ALTER TABLE tenant_module_route ADD COLUMN principal boolean NOT NULL DEFAULT false;
