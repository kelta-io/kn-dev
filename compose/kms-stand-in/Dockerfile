# The KMS stand-in (spec p10/18): server.mjs on Node 24, no dependency. Plain HTTP on 8200: core
# reaches it as a loopback sidecar (`KN_KMS_ENDPOINT=http://127.0.0.1:8200`), the one plain-HTTP
# destination the bootstrap allows (R14).
FROM node:24-alpine@sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8
WORKDIR /stand-in
COPY compose/kms-stand-in/server.mjs ./
USER node
EXPOSE 8200
CMD ["node", "server.mjs"]
