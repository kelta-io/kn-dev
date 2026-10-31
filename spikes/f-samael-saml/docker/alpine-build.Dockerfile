# musl build of the SP (dynamic): Alpine's xmlsec has no static archive.
FROM rust:1.99.1-alpine
RUN apk add --no-cache musl-dev clang-dev clang-libs pkgconf openssl-dev libxml2-dev xmlsec-dev \
 && chmod -R a+rwX /usr/local/rustup /usr/local/cargo
