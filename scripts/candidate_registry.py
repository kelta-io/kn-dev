"""Read candidate OCI metadata from GHCR; no push-log provenance fallback (p2/39)."""

import base64
import json
import re
import urllib.error
import urllib.parse
import urllib.request

from distribution import DIGEST, HTTP_TIMEOUT, MANIFEST_ACCEPT, Problem

MAX_DOCUMENT = 16 * 1024 * 1024


class SafeRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        if urllib.parse.urlsplit(newurl).scheme != "https":
            raise Problem("candidate registry refused an insecure redirect")
        redirected = super().redirect_request(request, fp, code, msg, headers, newurl)
        if redirected is not None:
            for name, _ in redirected.header_items():
                if name.lower() in ("authorization", "proxy-authorization", "cookie"):
                    redirected.remove_header(name)
        return redirected


class Registry:
    def __init__(self, repository: str, token: str | None, *, opener=None):
        if not re.fullmatch(r"ghcr\.io/kelta-io/[a-z0-9]+(?:[._-][a-z0-9]+)*(?:/[a-z0-9]+(?:[._-][a-z0-9]+)*)*", repository):
            raise Problem("candidate metadata requires a first-party GHCR repository")
        self.repository = repository
        self.path = repository.removeprefix("ghcr.io/")
        self.token = token
        self.bearer = None
        self.opener = opener or urllib.request.build_opener(SafeRedirect())

    def _read(self, request, limit=MAX_DOCUMENT):
        with self.opener.open(request, timeout=HTTP_TIMEOUT) as response:
            data = response.read(limit + 1)
        if len(data) > limit:
            raise Problem("candidate registry metadata exceeds its size limit")
        return data

    def _authorize(self, challenge: str):
        if not challenge.lower().startswith("bearer "):
            raise Problem("candidate registry did not supply supported authentication")
        params = dict(re.findall(r'(\w+)="([^"]*)"', challenge))
        if params.get("realm") != "https://ghcr.io/token" or params.get("service") != "ghcr.io":
            raise Problem("candidate registry authentication endpoint is not trusted")
        query = urllib.parse.urlencode({"service": "ghcr.io", "scope": f"repository:{self.path}:pull"})
        request = urllib.request.Request("https://ghcr.io/token?" + query)
        if self.token:
            basic = base64.b64encode(("x:" + self.token).encode()).decode()
            request.add_header("Authorization", "Basic " + basic)
        try:
            body = json.loads(self._read(request, 64 * 1024))
        except (ValueError, UnicodeDecodeError):
            raise Problem("candidate registry authentication returned invalid metadata") from None
        bearer = (body.get("token") or body.get("access_token")) if isinstance(body, dict) else None
        if not isinstance(bearer, str) or not bearer or len(bearer) > 16 * 1024 or any(ord(c) < 32 for c in bearer):
            raise Problem("candidate registry returned no valid pull token")
        self.bearer = bearer

    def _authenticate(self, challenge):
        try:
            self._authorize(challenge)
        except urllib.error.HTTPError as error:
            error.close()
            raise Problem(f"candidate registry pull authentication failed (HTTP {error.code})") from None
        except OSError:
            raise Problem("candidate registry authentication request failed") from None

    def fetch(self, kind: str, digest: str) -> bytes:
        if kind not in ("manifests", "blobs") or not DIGEST.fullmatch(digest):
            raise Problem("candidate registry reads metadata only by full digest")
        if self.token and not self.bearer:
            # Private packages can conceal existence with 404 rather than challenge.
            # GHCR's fixed token endpoint and explicit pull-only scope are trusted.
            self._authenticate('Bearer realm="https://ghcr.io/token",service="ghcr.io"')
        url = f"https://ghcr.io/v2/{self.path}/{kind}/{digest}"
        for attempt in range(2):
            request = urllib.request.Request(url, headers={"Accept": MANIFEST_ACCEPT})
            if self.bearer:
                request.add_header("Authorization", "Bearer " + self.bearer)
            try:
                return self._read(request)
            except urllib.error.HTTPError as error:
                challenge = error.headers.get("WWW-Authenticate", "")
                error.close()
                if error.code == 401 and attempt == 0 and urllib.parse.urlsplit(error.url).hostname == "ghcr.io":
                    self._authenticate(challenge)
                    continue
                raise Problem(f"candidate registry metadata unavailable (HTTP {error.code}); no provenance fallback is allowed") from None
            except (urllib.error.URLError, OSError):
                raise Problem("candidate registry metadata request failed") from None
        raise Problem("candidate registry authentication did not permit metadata access")
