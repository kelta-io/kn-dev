# Runtime for the musl (dynamic) SP build: xmlsec 1.3 loads its OpenSSL backend with
# libltdl at run time, so libxmlsec1-openssl.so must be present even though ldd omits it.
FROM alpine:3.24
RUN apk add --no-cache xmlsec libxml2 openssl libgcc
