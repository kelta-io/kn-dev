-- Kelta Next identity schema 0020 (kn-dev spec p9/08 R17, C8): an identity mail carries the
-- recipient's node. `org_node_id` is the node of the user's default assignment when the intent
-- was queued, NULL for the root (no foreign key across services). It is part of the identity
-- `immutable_delivery_identity` freezes, so a retry never changes it.

ALTER TABLE identity.delivery_intent ADD COLUMN org_node_id uuid;

CREATE OR REPLACE FUNCTION identity.immutable_delivery_identity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF ROW(NEW.id, NEW.tenant_id, NEW.user_id, NEW.work_id, NEW.link_id, NEW.purpose, NEW.template_key,
           NEW.source, NEW.subject_generation, NEW.credential_epoch, NEW.protected_at_creation, NEW.expires_at,
           NEW.org_node_id)
       IS DISTINCT FROM
       ROW(OLD.id, OLD.tenant_id, OLD.user_id, OLD.work_id, OLD.link_id, OLD.purpose, OLD.template_key,
           OLD.source, OLD.subject_generation, OLD.credential_epoch, OLD.protected_at_creation, OLD.expires_at,
           OLD.org_node_id)
       OR (OLD.message_id IS NOT NULL AND ROW(NEW.message_id, NEW.accepted_at, NEW.state)
           IS DISTINCT FROM ROW(OLD.message_id, OLD.accepted_at, OLD.state))
       OR (NEW.sealed_request IS NOT NULL AND NEW.sealed_request IS DISTINCT FROM OLD.sealed_request)
    THEN RAISE EXCEPTION 'immutable identity delivery state' USING ERRCODE = '23514'; END IF;
    RETURN NEW;
END $$;
