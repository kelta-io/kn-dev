\echo Use "CREATE EXTENSION kn_rate_clock" to load this file. \quit

CREATE FUNCTION rate_clock_sample_v1(
    OUT abi_version integer,
    OUT source_fingerprint text,
    OUT domain_id text,
    OUT boot_id text,
    OUT authority_term bigint,
    OUT tick_ns bigint,
    OUT resolution_ns bigint,
    OUT drift_ppm bigint,
    OUT supported boolean,
    OUT healthy boolean)
    RETURNS record
    AS 'MODULE_PATHNAME', 'kn_rate_clock_sample_v1'
    LANGUAGE C VOLATILE STRICT PARALLEL RESTRICTED;

REVOKE ALL ON FUNCTION rate_clock_sample_v1() FROM PUBLIC;
