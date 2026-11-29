import { randomInt } from "node:crypto";
import { credentialVariants } from "./credential-values.mjs";
export { credentialVariants } from "./credential-values.mjs";
/** Closed credential-result capture for HTTP-only acceptance clients. No Playwright import. */
import {
  beginRunSecretCapture,
  markRunSecretCaptureIncomplete,
  registerRunSecret,
} from "./run-secrets.mjs";
const LIMIT = 64 * 1024;
const object = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);
const bounded = (value: string): void => {
  if (!value || Buffer.byteLength(value) > LIMIT || /[\r\n\0]/.test(value))
    throw new Error("credential value limit");
};
export function registerGeneratedSecret(value: string): void {
  let complete: (() => void) | undefined;
  try {
    complete = beginRunSecretCapture();
    for (const variant of credentialVariants(value)) registerRunSecret(variant);
    complete();
  } catch {
    markRunSecretCaptureIncomplete();
    throw new Error("credential inventory incomplete");
  }
}

/**
 * A password the seeded rules accept, registered as a run secret. kn-identity refuses a password
 * holding any 3-character segment of the account's email local part or display name, and the
 * suites' accounts are `acc-…@example.com`, so random letters or hex hit `acc` or `com` by chance.
 * Digits cannot.
 */
export function generatedPassword(): string {
  const password = `Kq7${Array.from({ length: 32 }, () => randomInt(10)).join("")}x`;
  registerGeneratedSecret(password);
  return password;
}
const saveValue = (value: unknown, save: (secret: string) => void): void => {
  if (value === undefined) return;
  if (typeof value !== "string") throw new Error("credential value shape");
  bounded(value);
  save(value);
};
/** Inspect only OIDC top-level members and known resource types, never record variables. */
export function credentialDocument(
  body: unknown,
  save: (secret: string) => void,
): void {
  if (!object(body)) return;
  for (const key of [
    "access_token",
    "id_token",
    "refresh_token",
    "client_secret",
  ])
    saveValue(body[key], save);
  const row = object(body.data) ? body.data : undefined;
  const attributes = row && object(row.attributes) ? row.attributes : undefined;
  if (!attributes) return;
  if (row?.type === "personal-access-tokens") saveValue(attributes.token, save);
  if (row?.type === "claim-links" && attributes.url !== undefined) {
    if (typeof attributes.url !== "string")
      throw new Error("claim credential shape");
    bounded(attributes.url);
    const url = new URL(attributes.url);
    if (!["http:", "https:"].includes(url.protocol) || !url.hash.slice(1))
      throw new Error("claim credential shape");
    save(attributes.url);
    save(url.hash.slice(1));
    save(decodeURIComponent(url.hash.slice(1)));
  }
}
export const SESSION_COOKIE =
  /^(?:__Host-)?[A-Za-z0-9_]{1,40}-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
export function credentialCookies(
  value: string,
  save: (secret: string) => void,
): void {
  if (Buffer.byteLength(value) > LIMIT)
    throw new Error("credential cookie limit");
  for (const match of value.matchAll(
    /(?:^|[;\r\n,]\s*)([^=;,\s]+)=([^;\r\n,]*)/g,
  )) {
    if (
      match[2] &&
      (/^(?:__Secure-)?kn_rt$/.test(match[1]) || SESSION_COOKIE.test(match[1]))
    )
      save(match[2]);
  }
}
export function credentialHeader(
  name: string,
  value: string,
  save: (secret: string) => void,
): void {
  if (Buffer.byteLength(value) > LIMIT)
    throw new Error("credential header limit");
  if (name.toLowerCase() === "set-cookie") {
    credentialCookies(value, save);
  }
  if (name.toLowerCase() === "location") {
    const url = new URL(value, "https://capture.invalid");
    const code = url.searchParams.get("code");
    if (code) save(code);
  }
}
export interface CredentialResponse {
  url(): string;
  status(): number;
  headers(): Record<string, string>;
  headersArray(): Array<{ name: string; value: string }>;
  text(): Promise<string>;
}
const methods = new WeakMap<object, string>();
function credentialPath(url: string): boolean {
  return (
    /\/(?:oauth2\/(?:token|authorize|device_authorization)|auth\/|login(?:\/|$)|claim(?:-links)?(?:\/|$))/.test(
      new URL(url).pathname,
    ) ||
    /\/api\/(?:me|admin\/users\/[^/]+)\/tokens(?:\/[^/]+)?$/.test(
      new URL(url).pathname,
    )
  );
}
/**
 * A request error without Playwright's call log. The log lists every request header, the bearer
 * token among them, and a timeout or reset would carry it into the report (the gate's secret
 * scan then drops the whole report). Keeps the error's name and first line.
 */
export function requestError(error: unknown): Error {
  const scrubbed = new Error(
    (error instanceof Error ? error.message : String(error)).split("\n", 1)[0],
  );
  scrubbed.name = error instanceof Error ? error.name : "Error";
  return scrubbed;
}
/** Begin before a known mint attempt, including transport rejection after a server commit. */
export async function credentialRequest<T extends CredentialResponse>(
  url: string,
  operation: () => Promise<T>,
  method = "POST",
): Promise<T> {
  if (!credentialPath(url)) {
    try {
      return await operation();
    } catch (error) {
      throw requestError(error);
    }
  }
  let complete: (() => void) | undefined;
  try {
    complete = beginRunSecretCapture();
    const response = await operation();
    methods.set(response, method);
    await credentialText(response);
    complete();
    return response;
  } catch {
    markRunSecretCaptureIncomplete();
    throw new Error("credential request inventory incomplete");
  }
}
/** No request-body inspection or pre-network size limit: negative/budget jobs reach the server. */
export async function credentialText(
  response: CredentialResponse,
): Promise<string> {
  let complete: (() => void) | undefined;
  try {
    complete = beginRunSecretCapture();
    const pathname = new URL(response.url()).pathname;
    const token = /\/(?:oauth2\/token|auth\/direct-login)$/.test(pathname);
    const pat = /\/api\/(?:me|admin\/users\/[^/]+)\/tokens(?:\/[^/]+)?$/.test(
      pathname,
    );
    const claim = /\/claim-links$/.test(pathname);
    const headers = response.headersArray();
    const interesting =
      credentialPath(response.url()) ||
      headers.some((h) =>
        ["set-cookie", "location"].includes(h.name.toLowerCase()),
      );
    if (!interesting) {
      complete();
      return response.text();
    }
    if (
      headers.length > 512 ||
      headers.reduce(
        (sum, h) =>
          sum + Buffer.byteLength(h.name) + Buffer.byteLength(h.value),
        0,
      ) > LIMIT
    )
      throw new Error("header limit");
    const save = (value: string): void => {
      for (const variant of credentialVariants(value))
        registerRunSecret(variant);
    };
    for (const header of headers)
      credentialHeader(header.name, header.value, save);
    // Header credentials (cookies/callback code) do not make an ordinary resource
    // body a credential document. Preserve its full business/schema response untouched.
    if (!credentialPath(response.url())) {
      complete();
      return response.text();
    }
    const text = await response.text();
    if (Buffer.byteLength(text) > LIMIT)
      throw new Error("credential body limit");
    let body: unknown;
    try {
      body = JSON.parse(text);
    } catch {
      body = undefined;
    }
    credentialDocument(body, save);
    const status = response.status();
    const post = (methods.get(response) ?? "POST") === "POST";
    if (
      post &&
      token &&
      status === 200 &&
      (!object(body) ||
        typeof body.access_token !== "string" ||
        !body.access_token)
    )
      throw new Error("mint result missing");
    if (post && (pat || claim) && status === 201) {
      const row = object(body) && object(body.data) ? body.data : undefined;
      const attributes =
        row && object(row.attributes) ? row.attributes : undefined;
      if (
        pat &&
        (row?.type !== "personal-access-tokens" ||
          typeof attributes?.token !== "string" ||
          !attributes.token)
      )
        throw new Error("PAT mint missing");
      if (
        claim &&
        (row?.type !== "claim-links" || typeof attributes?.url !== "string")
      )
        throw new Error("claim mint missing");
    }
    complete();
    return text;
  } catch {
    markRunSecretCaptureIncomplete();
    throw new Error("credential response inventory incomplete");
  }
}
