# The vendor stand-in (spec p10/16 R36): server.mjs on Node 24, no dependency. HTTPS on 443 with
# the committed test-only leaf for `vendor.stand-in.test`, the tests' admin API on 8080. The image
# runs as `node`, which binds 443 only with `sysctls: net.ipv4.ip_unprivileged_port_start: 0`.
FROM node:24-alpine@sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8
WORKDIR /stand-in
COPY compose/vendor-stand-in/server.mjs ./
COPY compose/vendor-stand-in/certs ./certs
USER node
EXPOSE 443 8080
CMD ["node", "server.mjs"]
