#!/usr/bin/env python3
"""Exact design diagnostic only: NOT a rate limiter, DB implementation or runtime proof."""
from dataclasses import dataclass
from fractions import Fraction as F
import json
import random

# Perfect clocks suffice to disprove use of global lower-bound differences for active refill.
epsilon = F(1, 1000)
counterexample_period = F(10)
period = counterexample_period
real_first = F(100)
logical_at_debit = F(0)  # B just observed durable L0 and correctly credits no local elapsed.
tat = logical_at_debit + period
assert max(F(0), logical_at_debit) + period <= logical_at_debit + period  # first B1 allow
real_second = real_first + epsilon
# A retained its valid anchor (L0, Instant0). No clock fault, addition of peers or wall time.
logical_after_a = max(logical_at_debit, F(0) + real_second)
naive_second_allow = max(tat, logical_after_a) + period <= logical_after_a + period
ideal_second_allow = max(period, epsilon) + period <= epsilon + period
assert naive_second_allow and not ideal_second_allow
assert logical_after_a <= real_second  # Absolute lower bound is true but not sufficient.
assert logical_after_a - logical_at_debit > real_second - real_first

# Anchoring Instant BEFORE the L read can even break absolute lower-bound recovery progress.
read_begin, read_finish, returned_l = F(0), F(10), F(10)
assert returned_l + (read_finish - read_begin) > read_finish
assert returned_l + (read_finish - read_finish) <= read_finish

@dataclass(frozen=True)
class Anchor:
    generation: int
    logical: F
    after_read: F

# Restricted frozen recovery progress only: generation changes at closure; no admission/debits.
# The exact model assumes each elapsed proposal is a proven real-time LOWER bound.
checks = 0
restarts = 0
stale_rejected = 0
for seed in range(128):
    rng = random.Random(seed)
    now = F(0)
    origin = F(0)
    generation = 1
    logical = F(0)
    anchors = [None] * 4
    for step in range(256):
        now += F(rng.randrange(0, 8), 10)
        node = rng.randrange(4)
        action = rng.randrange(5)
        if action == 0:  # DB read finishes before local Instant sampling; response may be delayed.
            read_l = logical
            now += F(rng.randrange(0, 5), 10)
            anchors[node] = Anchor(generation, read_l, now)
        elif action == 1 and anchors[node] is not None:
            anchor = anchors[node]
            if anchor.generation != generation:
                stale_rejected += 1
            else:
                # May undercount suspend/drift, never overcount actual elapsed.
                elapsed_lower = (now - anchor.after_read) * F(rng.randrange(0, 11), 10)
                proposal = anchor.logical + elapsed_lower
                logical = max(logical, proposal)
        elif action == 2:
            anchors[node] = None  # local process restart gets no elapsed credit from old Instant.
            restarts += 1
        elif action == 3:
            generation += 1  # new frozen generation; old anchors deliberately retained as attacks.
            origin = now
            logical = F(0)
        # No writes/debits/exit are permitted inside this frozen progress model.
        assert F(0) <= logical <= now - origin
        checks += 1

# Positive algebra check: one fixed-origin, common post-lock provider is translation invariant.
# Not a throughput, provider, SQL, receipt or multi-process implementation test.
def step(tat, now, period, burst):
    before = now if tat is None else tat
    allowed = max(before, now) + period <= now + burst * period
    return allowed, max(before, now) + period if allowed else tat

provider_checks = 0
for seed in range(32):
    rng = random.Random(seed)
    central_state = {}
    provider_state = {}
    now = F(0)
    offset = F(123456789)
    for i in range(256):
        now += F(rng.randrange(0, 10), 100000)
        key = rng.randrange(40)
        period = F(3, 50000) if key % 2 else F(86400)
        a, at = step(central_state.get(key), now, period, 1)
        b, bt = step(provider_state.get(key), now + offset, period, 1)
        assert a == b
        if a:
            assert bt - offset == at
            central_state[key], provider_state[key] = at, bt
        provider_checks += 1
cold_first = sum(step(None, F(0), F(1), 1)[0] for _ in range(40))
assert cold_first == 40

# Concrete conservative interval policy: first cold debit at upper bound U=w.
# Next admit iff max(TAT,U)+T <= L+T. Earliest recurrent L is T+w.
interval_period, interval_width = F(3,50000), F(1,500)
interval_tat = interval_width + interval_period
assert max(interval_tat, interval_period + interval_width) + interval_period > 2*interval_period
next_lower = interval_period + interval_width
assert max(interval_tat, next_lower + interval_width) + interval_period > next_lower + interval_period
# Charging every new debit at U and testing full B1 against L actually cannot admit at all
# when U>L, unless charge is applied AFTER the admission test against prior debt.
# The favorable repaired policy tests prior TAT<=L, then charges max(TAT,U)+T.
assert interval_tat > interval_period
assert interval_tat <= next_lower
assert interval_period / (interval_period + interval_width) == F(3,103)

print(json.dumps({
    'status': 'exact design diagnostic, not production clock/SQL/admission evidence',
    'active_refill_counterexample': {
        'clock_quality': 'perfect, healthy, no restart or wall clock',
        'first_real_time': str(real_first), 'logical_debit_time': str(logical_at_debit),
        'period_seconds': str(counterexample_period), 'next_real_elapsed': str(epsilon),
        'next_logical_time': str(logical_after_a),
        'naive_second_allow': naive_second_allow, 'correct_second_allow': ideal_second_allow,
        'absolute_lower_bound_holds': logical_after_a <= real_second,
    },
    'simple_interval_repair_penalty': {'period_seconds': str(F(3,50000)), 'interval_width_seconds': str(F(1,500)), 'sustained_ratio_upper_bound': str(F(3,103)), 'note': 'recurrent B1 charge-at-upper / refill-at-lower; not a calibration measurement'},
    'before_read_anchor_counterexample': {'real_elapsed': '10', 'unsafe_progress': '20'},
    'common_post_lock_provider': {'translation_equivalence_checks': provider_checks, 'cold_B1_first_allows': cold_first, 'assumption': 'one trusted fixed-origin provider sample taken after all bundle locks'},
    'frozen_progress_only': {'invariant_checks': checks, 'local_restarts': restarts,
        'old_generation_proposals_rejected': stale_rejected,
        'assumption': 'every elapsed contribution is a proven real-time lower bound; no new debt'},
}, indent=2))
