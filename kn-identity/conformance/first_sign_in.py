#!/usr/bin/env python3
"""The bootstrap admin's first sign-in: replaces kn bootstrap's password (spec p1/09b R14, C16).

Usage: first_sign_in.py <issuer> <client id> <redirect uri> <email>
Reads FIRST_PASSWORD (kn bootstrap's) and NEW_PASSWORD from the environment, never arguments.

kn bootstrap flags its password (force_change), so the first sign-in shows the change form
instead of finishing at the client. This script does that sign-in once, as a browser would:
authorize, the sign-in form, the change form. The plans' browser then signs in with the new
password. It prints statuses and page titles only, never a value.

Exits 0 when the change finished at the client's redirect URI, 3 when the sign-in finished
without the change form (the password is not flagged, so the plans keep it), 1 otherwise.
Runs inside the runner container, on the suite's network; the issuer's certificate is
self-signed, so it is not verified. Standard library only.
"""

import html.parser
import http.cookiejar
import os
import re
import secrets
import ssl
import sys
import urllib.error
import urllib.parse
import urllib.request

TIMEOUT_SECONDS = 30
MAX_REDIRECTS = 5
NOT_FLAGGED = 3


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """Every redirect comes back as an answer: the last one carries the code to the client."""

    def redirect_request(self, *args, **kwargs):
        return None


class Form(html.parser.HTMLParser):
    """The first form's action and every named input's value."""

    def __init__(self, text):
        super().__init__()
        self.action, self.fields = None, {}
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "form" and self.action is None:
            self.action = a.get("action")
        elif tag == "input" and a.get("name"):
            self.fields[a["name"]] = a.get("value") or ""


class Failed(Exception):
    pass


def title(body):
    m = re.search(r"<title>(.*?)</title>", body, re.S)
    return m.group(1).strip() if m else "no title"


def main():
    issuer, client_id, redirect_uri, email = sys.argv[1:5]
    first, new = os.environ["FIRST_PASSWORD"], os.environ["NEW_PASSWORD"]
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    opener = urllib.request.build_opener(
        urllib.request.HTTPSHandler(context=ctx),
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
        NoRedirect,
    )

    def send(url, form=None):
        data = urllib.parse.urlencode(form).encode() if form is not None else None
        try:
            with opener.open(urllib.request.Request(url, data=data), timeout=TIMEOUT_SECONDS) as r:
                return r.status, r.headers, r.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as e:
            return e.code, e.headers, e.read().decode("utf-8", "replace")

    def at_client(status, headers):
        location = headers.get("Location", "") if 300 <= status < 400 else ""
        return location.startswith(redirect_uri + "?") and "code=" in location

    query = urllib.parse.urlencode({
        "response_type": "code", "client_id": client_id, "redirect_uri": redirect_uri,
        "scope": "openid", "state": secrets.token_urlsafe(16), "nonce": secrets.token_urlsafe(16),
    })
    url = f"{issuer}/oauth2/authorize?{query}"
    for _ in range(MAX_REDIRECTS):
        status, headers, body = send(url)
        if not 300 <= status < 400:
            break
        url = urllib.parse.urljoin(url, headers.get("Location", ""))
        if not url.startswith(issuer + "/"):
            raise Failed(f"authorize redirected away from the issuer ({status})")
    if status != 200 or "auth_request" not in (form := Form(body)).fields:
        raise Failed(f"no sign-in form: {status} {title(body)}")

    fields = dict(form.fields, username=email, password=first)
    status, headers, body = send(urllib.parse.urljoin(url, form.action or url), fields)
    if at_client(status, headers):
        print("first sign-in: finished without the change form; the password is not flagged")
        return NOT_FLAGGED
    if status != 200 or "change_request" not in (form := Form(body)).fields:
        raise Failed(f"no change form after the sign-in: {status} {title(body)}")

    fields = dict(form.fields, currentPassword=first, newPassword=new, confirmPassword=new)
    status, headers, body = send(urllib.parse.urljoin(url, form.action or url), fields)
    if not at_client(status, headers):
        raise Failed(f"the change did not finish at the client: {status} {title(body)}")
    print("first sign-in: the bootstrap password is replaced; the sign-in finished at the client")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Failed as e:
        print(f"first sign-in failed: {e}", file=sys.stderr)
        sys.exit(1)
