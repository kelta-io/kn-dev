import { registerComponent as e, useNavigation as t } from "@kn/shell-api";
import { useApi as n } from "@kn/sdk/react";
import { useT as r } from "@kn/ui";
import { Fragment as i, useCallback as a, useEffect as o, useId as s, useState as c } from "react";
import { Fragment as l, jsx as u, jsxs as d } from "react/jsx-runtime";
// src/api.ts
var f = "kn-observability", p = /^[0-9a-f]{32}$/, m = /^[0-9a-f]{16}$/;
function h(e) {
	if (typeof e != "string") return;
	let t = e.toLowerCase();
	return p.test(t) && !/^0+$/.test(t) ? t : void 0;
}
function g(e) {
	return typeof e == "string" && m.test(e) ? e : void 0;
}
var _ = (e) => typeof e == "object" && !!e && !Array.isArray(e), v = (e) => typeof e == "string" ? e : "", y = (e) => typeof e == "string" ? e : null, b = (e) => typeof e == "number" && Number.isFinite(e) ? e : 0, x = (e) => _(e) ? e : {}, S = (e) => Array.isArray(e) ? e : [];
function C(e, t) {
	let n = h(t.traceId);
	if (n !== void 0) return {
		id: v(e),
		traceId: n,
		startedAt: v(t.startedAt),
		durationMs: b(t.durationMs),
		method: v(t.method),
		path: v(t.path),
		route: v(t.route),
		status: typeof t.status == "number" ? t.status : null,
		user: y(t.user),
		requestId: y(t.requestId)
	};
}
function w(e) {
	let t = x(e), n = g(t.spanId);
	if (n !== void 0) return {
		spanId: n,
		parentSpanId: g(t.parentSpanId) ?? null,
		name: v(t.name),
		service: v(t.service),
		kind: v(t.kind),
		startedAt: v(t.startedAt),
		durationMs: b(t.durationMs),
		status: v(t.status),
		attributes: x(t.attributes)
	};
}
function T(e, t) {
	return {
		id: v(e),
		timestamp: v(t.timestamp),
		level: y(t.level),
		service: y(t.service),
		message: v(t.message),
		traceId: h(t.traceId),
		attributes: x(t.attributes)
	};
}
function E(e) {
	let t = x(e.links).next;
	if (typeof t != "string") return;
	let n = t.indexOf("?");
	return n < 0 ? [] : [...new URLSearchParams(t.slice(n + 1)).entries()];
}
function D(e) {
	let t = S(e.errors)[0];
	return _(t) && typeof t.code == "string" ? t.code : void 0;
}
async function O(e, t, n, r) {
	let i = await e.moduleRoute({
		method: "GET",
		path: `/${e.slug}/modules/${f}${t}`,
		query: n,
		headers: { accept: "application/vnd.api+json" },
		...r === void 0 ? {} : { signal: r }
	}), a = {};
	try {
		a = x(JSON.parse(new TextDecoder().decode(i.body)));
	} catch {
		a = {};
	}
	if (i.status >= 200 && i.status < 300) return {
		kind: "ok",
		value: a
	};
	let o = D(a);
	return i.status === 404 ? { kind: "not-found" } : i.status === 424 && o === "TELEMETRY_UNAVAILABLE" ? { kind: "unavailable" } : {
		kind: "failed",
		code: o
	};
}
function k(e, t) {
	let n = [];
	for (let r of S(e.data)) {
		let e = t(x(r).id, x(x(r).attributes));
		e !== void 0 && n.push(e);
	}
	let r = x(e.meta).sampleRatio;
	return {
		rows: n,
		next: E(e),
		sampleRatio: typeof r == "number" ? r : 1
	};
}
async function A(e, t, n) {
	let r = await O(e, "/requests", t, n);
	return r.kind === "ok" ? {
		kind: "ok",
		value: k(r.value, C)
	} : r;
}
async function j(e, t, n) {
	let r = await O(e, "/logs", t, n);
	return r.kind === "ok" ? {
		kind: "ok",
		value: k(r.value, T)
	} : r;
}
async function M(e, t, n) {
	let r = await O(e, `/requests/${t}`, [], n);
	if (r.kind !== "ok") return r;
	let i = x(x(r.value.data).attributes), a = [];
	for (let e of S(i.entries)) {
		let t = C(x(e).id, x(e));
		t !== void 0 && a.push(t);
	}
	let o = [];
	for (let e of S(i.spans)) {
		let t = w(e);
		t !== void 0 && o.push(t);
	}
	return {
		kind: "ok",
		value: {
			traceId: t,
			entries: a,
			spans: o
		}
	};
}
// src/state.ts
var N = [
	"1h",
	"6h",
	"24h",
	"7d"
], P = {
	"1h": 1,
	"6h": 6,
	"24h": 24,
	"7d": 168
};
function F(e) {
	let t = new URLSearchParams(window.location.search), n = {};
	for (let r of e) n[r] = t.get(r) ?? "";
	return n;
}
function I(e) {
	let [t, n] = c(() => F(e));
	return [t, a((e) => {
		n((t) => {
			let n = {
				...t,
				...e
			}, r = new URL(window.location.href);
			for (let [e, t] of Object.entries(n)) t === "" ? r.searchParams.delete(e) : r.searchParams.set(e, t);
			return window.history.replaceState(window.history.state, "", r), n;
		});
	}, [])];
}
function L(e, t, n, r = Date.now) {
	if (e === "custom") {
		let e = [], r = Date.parse(t), i = Date.parse(n);
		return Number.isFinite(r) && e.push(["filter[from]", new Date(r).toISOString()]), Number.isFinite(i) && e.push(["filter[to]", new Date(i).toISOString()]), e;
	}
	let i = P[N.includes(e) ? e : "1h"], a = r();
	return [["filter[from]", (/* @__PURE__ */ new Date(a - i * 36e5)).toISOString()], ["filter[to]", new Date(a).toISOString()]];
}
// src/RangeControl.tsx
function R({ range: e, from: t, to: n, onChange: i }) {
	let a = r(), o = s(), c = e === "" ? "1h" : e;
	return /* @__PURE__ */ d("fieldset", {
		"data-testid": "kn-observability-range",
		children: [
			/* @__PURE__ */ u("label", {
				htmlFor: `${o}-range`,
				children: a("module.kn-observability.range.label")
			}),
			/* @__PURE__ */ d("select", {
				id: `${o}-range`,
				value: c,
				onChange: (e) => i({ range: e.target.value }),
				children: [N.map((e) => /* @__PURE__ */ u("option", {
					value: e,
					children: a(`module.kn-observability.range.${e}`)
				}, e)), /* @__PURE__ */ u("option", {
					value: "custom",
					children: a("module.kn-observability.range.custom")
				})]
			}),
			c === "custom" && /* @__PURE__ */ d(l, { children: [
				/* @__PURE__ */ u("label", {
					htmlFor: `${o}-from`,
					children: a("module.kn-observability.range.from")
				}),
				/* @__PURE__ */ u("input", {
					id: `${o}-from`,
					type: "datetime-local",
					value: t,
					onChange: (e) => i({ from: e.target.value })
				}),
				/* @__PURE__ */ u("label", {
					htmlFor: `${o}-to`,
					children: a("module.kn-observability.range.to")
				}),
				/* @__PURE__ */ u("input", {
					id: `${o}-to`,
					type: "datetime-local",
					value: n,
					onChange: (e) => i({ to: e.target.value })
				})
			] })
		]
	});
}
function z({ kind: e }) {
	let t = r();
	return e === "unavailable" ? /* @__PURE__ */ u("p", {
		"data-testid": "kn-observability-unavailable",
		children: t("module.kn-observability.unavailable")
	}) : e === "not-found" ? /* @__PURE__ */ u("p", {
		"data-testid": "kn-observability-not-found",
		children: t("module.kn-observability.not-found")
	}) : /* @__PURE__ */ u("p", {
		"data-testid": "kn-observability-error",
		children: t("module.kn-observability.error")
	});
}
function B({ values: e }) {
	let t = r(), n = Object.entries(e);
	return /* @__PURE__ */ u("dl", {
		"aria-label": t("module.kn-observability.attributes"),
		children: n.map(([e, t]) => /* @__PURE__ */ d("div", { children: [/* @__PURE__ */ u("dt", { children: e }), /* @__PURE__ */ u("dd", { children: typeof t == "string" ? t : JSON.stringify(t) })] }, e))
	});
}
// src/useList.ts
function V(e, t, n) {
	let [r, i] = c({ kind: "loading" });
	return o(() => {
		let n = new AbortController();
		return i({ kind: "loading" }), e(t(), n.signal).then((e) => {
			n.signal.aborted || i(e);
		}, () => {
			n.signal.aborted || i({ kind: "unavailable" });
		}), () => n.abort();
	}, [n]), r;
}
// src/RequestList.tsx
var H = [
	"range",
	"from",
	"to",
	"method",
	"status",
	"path",
	"user",
	"requestId"
], U = [
	"GET",
	"HEAD",
	"POST",
	"PUT",
	"PATCH",
	"DELETE",
	"OPTIONS"
], W = [
	"1xx",
	"2xx",
	"3xx",
	"4xx",
	"5xx"
], G = "kn-observability.request";
function K(e) {
	let t = L(e.range, e.from, e.to);
	for (let n of [
		"method",
		"status",
		"path",
		"user",
		"requestId"
	]) e[n] !== "" && t.push([`filter[${n}]`, e[n]]);
	return t;
}
function q({ testId: e }) {
	let i = r(), a = n(), o = t(), [s, l] = I(H), [f, p] = c(void 0), [m, h] = c(0), g = V((e, t) => A(a, e, t), () => f ?? K(s), JSON.stringify([
		s,
		f,
		m
	])), _ = (e) => {
		p(void 0), l(e);
	};
	return /* @__PURE__ */ d("section", {
		"data-testid": e,
		children: [
			/* @__PURE__ */ u(R, {
				range: s.range,
				from: s.from,
				to: s.to,
				onChange: _
			}),
			/* @__PURE__ */ d("fieldset", { children: [
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.method"), /* @__PURE__ */ d("select", {
					value: s.method,
					onChange: (e) => _({ method: e.target.value }),
					children: [/* @__PURE__ */ u("option", {
						value: "",
						children: i("module.kn-observability.filter.any")
					}), U.map((e) => /* @__PURE__ */ u("option", {
						value: e,
						children: e
					}, e))]
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.status"), /* @__PURE__ */ d("select", {
					value: s.status,
					onChange: (e) => _({ status: e.target.value }),
					children: [/* @__PURE__ */ u("option", {
						value: "",
						children: i("module.kn-observability.filter.any")
					}), W.map((e) => /* @__PURE__ */ u("option", {
						value: e,
						children: e
					}, e))]
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.path"), /* @__PURE__ */ u("input", {
					value: s.path,
					maxLength: 200,
					onChange: (e) => _({ path: e.target.value })
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.user"), /* @__PURE__ */ u("input", {
					value: s.user,
					onChange: (e) => _({ user: e.target.value.trim() })
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.request-id"), /* @__PURE__ */ u("input", {
					value: s.requestId,
					maxLength: 64,
					onChange: (e) => _({ requestId: e.target.value.trim() })
				})] })
			] }),
			/* @__PURE__ */ u("button", {
				type: "button",
				onClick: () => {
					p(void 0), h((e) => e + 1);
				},
				children: i("module.kn-observability.refresh")
			}),
			g.kind === "loading" && /* @__PURE__ */ u("p", { children: i("module.kn-observability.loading") }),
			(g.kind === "unavailable" || g.kind === "failed" || g.kind === "not-found") && /* @__PURE__ */ u(z, { kind: g.kind }),
			g.kind === "ok" && g.value.sampleRatio < 1 && /* @__PURE__ */ u("p", {
				"data-testid": "kn-observability-sampled",
				children: i("module.kn-observability.sampled", { percent: Math.round(g.value.sampleRatio * 1e3) / 10 })
			}),
			g.kind === "ok" && g.value.rows.length === 0 && /* @__PURE__ */ u("p", {
				"data-testid": "kn-observability-empty",
				children: i("module.kn-observability.empty")
			}),
			g.kind === "ok" && g.value.rows.length > 0 && /* @__PURE__ */ d("table", { children: [/* @__PURE__ */ u("thead", { children: /* @__PURE__ */ d("tr", { children: [
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.time") }),
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.method") }),
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.path") }),
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.status") }),
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.duration") }),
				/* @__PURE__ */ u("th", { children: i("module.kn-observability.column.trace") })
			] }) }), /* @__PURE__ */ u("tbody", { children: g.value.rows.map((e) => /* @__PURE__ */ d("tr", {
				"data-testid": "kn-observability-request-row",
				tabIndex: 0,
				onClick: () => o.navigate("kn-observability.request", { traceId: e.traceId }),
				onKeyDown: (t) => {
					t.key === "Enter" && o.navigate("kn-observability.request", { traceId: e.traceId });
				},
				children: [
					/* @__PURE__ */ u("td", { children: e.startedAt }),
					/* @__PURE__ */ u("td", { children: e.method }),
					/* @__PURE__ */ u("td", { children: e.path }),
					/* @__PURE__ */ u("td", { children: e.status === null ? "" : String(e.status) }),
					/* @__PURE__ */ u("td", { children: `${e.durationMs.toFixed(1)} ms` }),
					/* @__PURE__ */ u("td", { children: /* @__PURE__ */ u("a", {
						href: o.href("kn-observability.request", { traceId: e.traceId }),
						children: e.traceId.slice(0, 16)
					}) })
				]
			}, e.id)) })] }),
			g.kind === "ok" && g.value.next !== void 0 && /* @__PURE__ */ u("button", {
				type: "button",
				onClick: () => p(g.value.next),
				children: i("module.kn-observability.next")
			})
		]
	});
}
// src/LogList.tsx
var J = [
	"range",
	"from",
	"to",
	"q",
	"level",
	"service",
	"traceId"
], Y = [
	"trace",
	"debug",
	"info",
	"warn",
	"error"
];
function X(e) {
	let t = L(e.range, e.from, e.to);
	for (let n of [
		"q",
		"level",
		"service",
		"traceId"
	]) e[n] !== "" && t.push([`filter[${n}]`, e[n]]);
	return t;
}
function Z({ testId: e }) {
	let i = r(), a = n(), s = t(), [l, f] = I(J), [p, m] = c(l.q), [h, g] = c(void 0), [_, v] = c(0), [y, b] = c(void 0);
	o(() => {
		if (p === l.q) return;
		let e = setTimeout(() => {
			g(void 0), f({ q: p });
		}, 400);
		return () => clearTimeout(e);
	}, [
		p,
		l.q,
		f
	]);
	let x = V((e, t) => j(a, e, t), () => h ?? X(l), JSON.stringify([
		l,
		h,
		_
	])), S = (e) => {
		g(void 0), f(e);
	};
	return /* @__PURE__ */ d("section", {
		"data-testid": e,
		children: [
			/* @__PURE__ */ u(R, {
				range: l.range,
				from: l.from,
				to: l.to,
				onChange: S
			}),
			/* @__PURE__ */ d("fieldset", { children: [
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.q"), /* @__PURE__ */ u("input", {
					value: p,
					maxLength: 200,
					onChange: (e) => m(e.target.value)
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.level"), /* @__PURE__ */ d("select", {
					value: l.level,
					onChange: (e) => S({ level: e.target.value }),
					children: [/* @__PURE__ */ u("option", {
						value: "",
						children: i("module.kn-observability.filter.any")
					}), Y.map((e) => /* @__PURE__ */ u("option", {
						value: e,
						children: e
					}, e))]
				})] }),
				/* @__PURE__ */ d("label", { children: [i("module.kn-observability.filter.service"), /* @__PURE__ */ u("input", {
					value: l.service,
					maxLength: 64,
					onChange: (e) => S({ service: e.target.value.trim() })
				})] })
			] }),
			/* @__PURE__ */ u("button", {
				type: "button",
				onClick: () => {
					g(void 0), v((e) => e + 1);
				},
				children: i("module.kn-observability.refresh")
			}),
			/* @__PURE__ */ u(Q, {
				list: x,
				open: y,
				setOpen: b,
				href: (e) => s.href(G, { traceId: e })
			}),
			x.kind === "ok" && x.value.next !== void 0 && /* @__PURE__ */ u("button", {
				type: "button",
				onClick: () => g(x.value.next),
				children: i("module.kn-observability.next")
			})
		]
	});
}
function Q({ list: e, open: t, setOpen: n, href: a }) {
	let o = r();
	return e.kind === "loading" ? /* @__PURE__ */ u("p", { children: o("module.kn-observability.loading") }) : e.kind === "ok" ? e.value.rows.length === 0 ? /* @__PURE__ */ u("p", {
		"data-testid": "kn-observability-empty",
		children: o("module.kn-observability.empty")
	}) : /* @__PURE__ */ d("table", { children: [/* @__PURE__ */ u("thead", { children: /* @__PURE__ */ d("tr", { children: [
		/* @__PURE__ */ u("th", { children: o("module.kn-observability.column.timestamp") }),
		/* @__PURE__ */ u("th", { children: o("module.kn-observability.column.level") }),
		/* @__PURE__ */ u("th", { children: o("module.kn-observability.column.service") }),
		/* @__PURE__ */ u("th", { children: o("module.kn-observability.column.message") }),
		a !== void 0 && /* @__PURE__ */ u("th", { children: o("module.kn-observability.column.trace") })
	] }) }), /* @__PURE__ */ u("tbody", { children: e.value.rows.map((e) => /* @__PURE__ */ d(i, { children: [/* @__PURE__ */ d("tr", {
		"data-testid": "kn-observability-log-row",
		"aria-expanded": t === e.id,
		tabIndex: 0,
		onClick: () => n(t === e.id ? void 0 : e.id),
		onKeyDown: (r) => {
			r.key === "Enter" && n(t === e.id ? void 0 : e.id);
		},
		children: [
			/* @__PURE__ */ u("td", { children: e.timestamp }),
			/* @__PURE__ */ u("td", { children: /* @__PURE__ */ u("span", {
				"data-level": e.level ?? "",
				children: e.level ?? ""
			}) }),
			/* @__PURE__ */ u("td", { children: e.service ?? "" }),
			/* @__PURE__ */ u("td", { children: e.message }),
			a !== void 0 && /* @__PURE__ */ u("td", { children: e.traceId !== void 0 && /* @__PURE__ */ u("a", {
				"data-testid": "kn-observability-trace-link",
				href: a(e.traceId),
				onClick: (e) => e.stopPropagation(),
				children: e.traceId.slice(0, 16)
			}) })
		]
	}), t === e.id && /* @__PURE__ */ u("tr", { children: /* @__PURE__ */ u("td", {
		colSpan: a === void 0 ? 4 : 5,
		children: /* @__PURE__ */ u(B, { values: e.attributes })
	}) })] }, e.id)) })] }) : /* @__PURE__ */ u(z, { kind: e.kind });
}
// src/RequestDetail.tsx
var $ = 6e4;
function ee(e) {
	let t = new Map(e.map((e) => [e.spanId, e])), n = (e, r) => {
		let i = e.parentSpanId === null ? void 0 : t.get(e.parentSpanId);
		return i === void 0 || r.has(i.spanId) ? 0 : (r.add(i.spanId), n(i, r) + 1);
	};
	return [...e].sort((e, t) => Date.parse(e.startedAt) - Date.parse(t.startedAt)).map((e) => ({
		span: e,
		depth: n(e, /* @__PURE__ */ new Set([e.spanId]))
	}));
}
function te({ testId: e, props: t }) {
	let i = r(), a = n(), s = h(t.traceId), [l, f] = c({ kind: "loading" }), [p, m] = c("spans"), [g, _] = c(void 0);
	if (o(() => {
		if (s === void 0) {
			f({ kind: "not-found" });
			return;
		}
		let e = new AbortController();
		return f({ kind: "loading" }), M(a, s, e.signal).then((t) => {
			e.signal.aborted || f(t);
		}, () => {
			e.signal.aborted || f({ kind: "unavailable" });
		}), () => e.abort();
	}, [a, s]), l.kind === "loading") return /* @__PURE__ */ u("p", {
		"data-testid": e,
		children: i("module.kn-observability.loading")
	});
	if (l.kind !== "ok") return /* @__PURE__ */ u("section", {
		"data-testid": e,
		children: /* @__PURE__ */ u(z, { kind: l.kind })
	});
	let v = l.value, y = v.entries[0], b = ee(v.spans), x = b.map((e) => Date.parse(e.span.startedAt)).filter(Number.isFinite), S = x.length === 0 ? 0 : Math.min(...x), C = b.reduce((e, t) => Math.max(e, (Date.parse(t.span.startedAt) || S) + t.span.durationMs), S), w = Math.max(C - S, 1);
	return /* @__PURE__ */ d("section", {
		"data-testid": e,
		children: [
			y !== void 0 && /* @__PURE__ */ d("dl", { children: [
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.column.method") }),
				/* @__PURE__ */ u("dd", { children: y.method }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.detail.route") }),
				/* @__PURE__ */ u("dd", { children: y.route }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.column.path") }),
				/* @__PURE__ */ u("dd", { children: y.path }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.column.status") }),
				/* @__PURE__ */ u("dd", { children: y.status === null ? "" : String(y.status) }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.column.duration") }),
				/* @__PURE__ */ u("dd", { children: `${y.durationMs.toFixed(1)} ms` }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.detail.started") }),
				/* @__PURE__ */ u("dd", { children: y.startedAt }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.detail.user") }),
				/* @__PURE__ */ u("dd", { children: y.user ?? "" }),
				/* @__PURE__ */ u("dt", { children: i("module.kn-observability.detail.request-id") }),
				/* @__PURE__ */ u("dd", { children: y.requestId ?? "" })
			] }),
			/* @__PURE__ */ d("div", {
				role: "tablist",
				children: [/* @__PURE__ */ u("button", {
					type: "button",
					role: "tab",
					"aria-selected": p === "spans",
					onClick: () => m("spans"),
					children: i("module.kn-observability.tab.spans")
				}), /* @__PURE__ */ u("button", {
					type: "button",
					role: "tab",
					"aria-selected": p === "logs",
					onClick: () => m("logs"),
					children: i("module.kn-observability.tab.logs")
				})]
			}),
			p === "spans" && /* @__PURE__ */ u("ol", {
				role: "tabpanel",
				children: b.map(({ span: e, depth: t }) => {
					let n = Date.parse(e.startedAt), r = Number.isFinite(n) ? (n - S) / w * 100 : 0, i = Math.max(e.durationMs / w * 100, .5);
					return /* @__PURE__ */ d("li", {
						"data-testid": "kn-observability-span-row",
						"data-depth": t,
						style: { paddingInlineStart: `${t}rem` },
						children: [
							/* @__PURE__ */ d("button", {
								type: "button",
								"aria-expanded": g === e.spanId,
								onClick: () => _(g === e.spanId ? void 0 : e.spanId),
								children: [
									/* @__PURE__ */ u("span", { children: e.service }),
									" ",
									/* @__PURE__ */ u("span", { children: e.name }),
									" ",
									/* @__PURE__ */ u("span", { children: `${e.durationMs.toFixed(1)} ms` })
								]
							}),
							/* @__PURE__ */ u("div", {
								"aria-hidden": "true",
								style: {
									position: "relative",
									height: "0.5rem"
								},
								children: /* @__PURE__ */ u("div", {
									"data-status": e.status,
									style: {
										position: "absolute",
										insetInlineStart: `${Math.min(r, 100)}%`,
										width: `${Math.min(i, 100)}%`,
										height: "100%",
										background: "currentColor"
									}
								})
							}),
							g === e.spanId && /* @__PURE__ */ u(B, { values: e.attributes })
						]
					}, e.spanId);
				})
			}),
			p === "logs" && /* @__PURE__ */ u(ne, {
				trace: v.traceId,
				first: S,
				last: C
			})
		]
	});
}
function ne({ trace: e, first: t, last: r }) {
	let i = n(), [a, o] = c(void 0), s = V((e, t) => j(i, e, t), () => [
		["filter[traceId]", e],
		["filter[from]", (/* @__PURE__ */ new Date(t - $)).toISOString()],
		["filter[to]", new Date(r + $).toISOString()]
	], e);
	return /* @__PURE__ */ u("div", {
		role: "tabpanel",
		children: /* @__PURE__ */ u(Q, {
			list: s,
			open: a,
			setOpen: o,
			href: void 0
		})
	});
}
// src/components.ts
var re = e("kn-observability.request-list", q), ie = e("kn-observability.request-detail", te), ae = e("kn-observability.log-list", Z);
export { ae as logList, ie as requestDetail, re as requestList };
