# PostgreSQL with the rate admission clock (spec p2/18-clock-source-contract §6). Both stages start
# from the stock image compose/infra.yaml pins, so the server is the same build.
ARG POSTGRES_IMAGE=postgres:15@sha256:baa22e6286bf832cb147b8bb5aa9d8bc999846d69c21d11bf63f58fbeed1fa48

FROM ${POSTGRES_IMAGE} AS build
RUN apt-get update \
 && apt-get install -y --no-install-recommends gcc libc6-dev make "postgresql-server-dev-${PG_MAJOR}"
WORKDIR /src
COPY Makefile kn_rate_clock.c kn_rate_clock.control kn_rate_clock--1.0.sql ./
RUN make && make install DESTDIR=/out

FROM ${POSTGRES_IMAGE}
COPY --from=build /out/usr/ /usr/
COPY 20-kn-rate-clock.sh /docker-entrypoint-initdb.d/
