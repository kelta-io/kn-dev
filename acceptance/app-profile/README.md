# app-profile acceptance suite (kn-dev spec p10/15 R31, R32)

A reference client of the customer app profile (`kn-protocol/docs/app-profile.md`): it signs in with
the authorization code flow and PKCE, runs the boot reads, a record round trip, a deprecated-operation
check, the OpenAPI document and the realtime socket, using only the public API. Each test is named
by the profile section it proves (`app › <section> › <behaviour>`) and tagged `forSlice('p10/15')`.

Status: planned. The suite is not wired into CI yet; the profile's `Test:` lines name the cases it
must hold. Build it on `acceptance/identity` and `acceptance/api`'s support code.
