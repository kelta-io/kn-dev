// One ownership table for both per-operation cases and all aggregate conformance loops.
// This is test selection, never an application router or an authorization policy.
export const COHORT_SLICES = Object.freeze([
  "p2-01",
  "p2-02",
  "p2-03",
  "p2-04",
  "p2-05",
  "p2-06",
  "p2-07",
  "p2-08",
  "p2-09",
  "p2-09a",
  "p2-10",
  "p2-13",
  "p2-14",
  "p2-15",
  "p2-16",
  "p2-40",
]);
export const COHORT_NAME = "implemented-platform-cohort";
const OWNERS = [
  [/^\/api\/admin\/audit-events(?:\/|$)/, "p2/11"],
  [/^\/api\/admin\/config\/(plans|applies|approvals)(?:\/|$)/, "p2/31"],
  [/^\/api\/admin\/config\/exports$/, "p2/20"],
  [/^\/api\/admin\/config\/state$/, "p2/37"],
  [/^\/api\/admin\/config\/audit(?:\/|$)/, "p2/19"],
  [/^\/api\/admin\/config\/types\/\{type\}\/items\/\{key\}\/packaged$/, "p2/41"],
  [/^\/api\/admin\/(tenants\/\{tenantId\}\/)?config\/item-resets$/, "p2/41"],
  [/^\/api\/admin\/config(?:\/|$)/, "p2/08"],
  [/^\/api\/admin\/tiers(?:\/|$)/, "p2/06"],
  [/^\/api\/admin\/tenants\/\{tenantId\}\//, "p2/06"],
  [/^\/api\/notify(?:\/|$)/, "p2/07"],
  [/^\/api\/ui\/manifest$/, "p2/09a"],
  [/^\/api\/\{collection\}\/_aggregate$/, "p2/03"],
  [/^\/api\/(me|admin\/users\/\{userId\})\/tokens(?:\/|$)/, "p2/01"],
  [/^\/api\/formula-checks$/, "p2/16"],
  [/^\/api\/(_search|admin\/search-indexes|admin\/search-reindexes)(?:\/|$)/, "p2/32"],
  [/^\/api\/report-(checks|previews)$/, "p11/01"],
  [/^\/api\/(admin\/)?report-(runs|drills|shares|transfers|grantees|registrations)(?:\/|$)/, "p11/02"],
  [/^\/api\/metric-definitions(?:\/|$)/, "p8/09"],
  [/^\/api\/me\/list-views(?:\/|$)/, "p2/28"],
  [/^\/api\/me\/setting-values(?:\/|$)/, "p2/23"],
  [/^\/api\/me\/ui-menus(?:\/|$)/, "p2/22"],
  [/^\/api\/(ui-view-validations|ui-views\/\{name\}\/render)$/, "p2/29"],
  [/^\/api\/ui\/(messages|safe\/)/, "p2/41"],
  [/^\/api\/\{collection\}\/_history$/, "p2/30"],
  [/^\/\{slug\}\/(admin-password-resets|user-invitations|user-delivery-work\/)/, "p2/17"],
  [/^\/\{slug\}\/connected-app-(secrets|grants)(?:\/|$)/, "p5/08"],
];
export function operationOwner(op) {
  if (
    op.method === "GET" &&
    /^\/api\/collection-definitions(?:\/|$)/.test(op.path)
  )
    return "p2/10";
  return OWNERS.find(([pattern]) => pattern.test(op.path))?.[1] ?? "p2/40";
}
const keys = (obj, names) =>
  obj !== null &&
  typeof obj === "object" &&
  !Array.isArray(obj) &&
  JSON.stringify(Object.keys(obj).sort()) === JSON.stringify([...names].sort());
export function validateOperationScope(
  scope,
  manifestSha256,
  operationsSha256,
) {
  if (
    !keys(scope, [
      "kind",
      "name",
      "manifestSha256",
      "operationsSha256",
      "slices",
    ]) ||
    scope.kind !== "milestone-operation-scope" ||
    scope.name !== COHORT_NAME ||
    !/^[a-f0-9]{64}$/.test(manifestSha256) ||
    scope.manifestSha256 !== manifestSha256 ||
    !/^[a-f0-9]{64}$/.test(operationsSha256) ||
    scope.operationsSha256 !== operationsSha256 ||
    !Array.isArray(scope.slices) ||
    JSON.stringify([...scope.slices].sort()) !==
      JSON.stringify([...COHORT_SLICES].sort())
  ) {
    throw new Error("invalid milestone operation scope binding");
  }
  return scope;
}
export function projectOperations(operations, scope) {
  const identities = new Set(),
    routes = new Set();
  for (const op of operations) {
    const route = `${op.method} ${op.path}`;
    if (
      typeof op.operationId !== "string" ||
      !op.operationId ||
      identities.has(op.operationId) ||
      routes.has(route)
    )
      throw new Error("duplicate or invalid conformance operation identity");
    identities.add(op.operationId);
    routes.add(route);
  }
  if (scope === undefined) return operations; // Official complete operation universe is unchanged.
  const allowed = new Set(scope.slices.map((slice) => slice.replace("-", "/")));
  return operations.filter((op) => allowed.has(operationOwner(op)));
}
