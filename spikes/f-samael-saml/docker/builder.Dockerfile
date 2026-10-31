# Build image for the samael spike. samael's default `xmlsec` feature runs bindgen against the
# xmlsec1 headers and links libxmlsec1 + libxmlsec1-openssl + libxml2 + OpenSSL dynamically.
FROM rust:1.99.1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends libxmlsec1-dev libclang-dev pkg-config xmlsec1 \
 && rm -rf /var/lib/apt/lists/* \
 && rustup component add rustfmt clippy \
 && chmod -R a+rwX /usr/local/rustup /usr/local/cargo
