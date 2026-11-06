#!/usr/bin/env python3
"""Deterministic reservation-protocol counterexamples; not a distributed implementation.

No randomness, external packages, simulated pass criteria, or retries. Fraction arithmetic
keeps the central token/GCRA-envelope oracle exact. First attempts are real outcomes.
"""
from fractions import Fraction
import json

class Central:
    def __init__(self, rate=Fraction(1), burst=1):
        self.rate, self.burst = rate, Fraction(burst)
        self.balance, self.last = Fraction(burst), Fraction(0)
    def admit(self, at):
        at = Fraction(at)
        self.balance = min(self.burst, self.balance + (at-self.last)*self.rate)
        self.last = at
        if self.balance < 1:
            return False
        self.balance -= 1
        return True

class LocalReservations:
    """Only conservation-safe local credits; a miss can queue demand, never wait remotely."""
    def __init__(self, holdings=None):
        self.holdings = dict(holdings or {})
    def admit(self, owner, keys):
        if not all(self.holdings.get((owner, k), 0) >= 1 for k in keys):
            return 503
        for k in keys:
            self.holdings[owner, k] -= 1
        return 200

def cold_one_shot():
    # Arbitrarily positive bounded controller latency: replies can follow each request.
    # All40 keys are new, within even the minimum1024 default active-key cap.
    central = {f'ip-{i}': Central() for i in range(40)}
    local = LocalReservations()
    replies, oracle = [], []
    for i in range(40):
        k = f'ip-{i}'
        oracle.append(central[k].admit(Fraction(i)))
        replies.append(local.admit('A', [k]))
        # Background work completes promptly AFTER the response. No second request occurs.
        local.holdings['A', k] = 1
    assert sum(oracle) == 40 and replies == [503]*40
    return dict(offered=40, oracle_accepted=sum(oracle), protocol_accepted=replies.count(200),
                first_attempt_503=replies.count(503), keys=40)

def nonowner_underload():
    # Warm, fully refilled B1 key, positive below-rate arrival gaps; no cold-key assumption.
    # Before each request its valid single credit is at A. Request goes to B.
    oracle, accepted = Central(), 0
    local = LocalReservations({('A','tenant'):1})
    for i in range(40):
        assert oracle.admit(Fraction(5*i,4))  # offered0.8r, gap1.25s
        assert local.admit('B',['tenant']) == 503
        # Actual current proposal may migrate after the first miss; this is the smallest
        # single-event counterexample repeated over independent keys/owner placements.
        accepted += 0
    return dict(note='single-event placement repeated; not a claimed FIFO execution',
                offered=40, oracle_accepted=40, protocol_accepted=accepted)

def complementary_holdings():
    # Each head conserves B1 exactly. Tenant credit at A, hot user's credit at B.
    # Neither replica has a locally spendable bundle, while the central pair is refilled.
    local = LocalReservations({('A','tenant'):1, ('B','user'):1})
    before = dict(local.holdings)
    assert local.admit('A',['tenant','user']) == 503
    assert local.admit('B',['tenant','user']) == 503
    assert local.holdings == before
    tenant, user = Central(), Central()
    assert tenant.admit(0) and user.admit(0)
    return dict(central_pair_admitted=True, owner_A_status=503, owner_B_status=503,
                outstanding_tenant=1, outstanding_user=1, debit_on_rejection=0)

def unsupported_timing():
    r, burst = Fraction(1_000_000,60), 1
    A = Fraction(burst)/r/50
    J = A/20
    assert A == Fraction(12,10_000_000) and J == Fraction(6,100_000_000)
    return dict(requests_per_minute=1_000_000, burst=burst,
                max_A_nanoseconds=int(A*10**9), max_J_nanoseconds=int(J*10**9))

def b1_partition_indistinguishability():
    # Two isolated ingress replicas have identical prior history. If either must locally
    # accept its first isolated admissible request, simultaneous arrivals spend2 againstB1.
    # If only designatedA may accept, an only-B arrival is unnecessarily refused100%.
    available_everywhere = (True, True)
    safe_owner = (True, False)
    assert sum(available_everywhere)>1 and not safe_owner[1]
    return dict(universal_local_first_admission_spend=2, global_burst=1,
                safe_designated_owner_only_B_first_attempt_accepted=False)

def main():
    result = dict(cold_one_shot=cold_one_shot(),
                  warm_nonowner=nonowner_underload(),
                  paired_holdings=complementary_holdings(),
                  timing=unsupported_timing(),
                  indistinguishability=b1_partition_indistinguishability())
    print(json.dumps(result, indent=2))

if __name__ == '__main__':
    main()
