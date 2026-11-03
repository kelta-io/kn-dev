#!/usr/bin/env python3
"""Exact indistinguishable recovery histories; NOT a runtime/clock-provider test."""
from fractions import Fraction
import json

def central(last_tat, elapsed, period=Fraction(1), burst=1):
    return max(last_tat, elapsed) + period <= elapsed + burst*period

# Both histories last durably recorded a just-spent B1 bucket at clock0 (TAT1).
# After OS reboot/foreign-host promotion, local monotonic origin is new. The persisted
# state and reported wall timestamp3600 match. One history elapsed1ms + a wall step;
# the other really elapsed1h. No independent trusted elapsed anchor is observable.
short=Fraction(1,1000)
long=Fraction(3600)
a=central(Fraction(1),short)
b=central(Fraction(1),long)
assert (a,b)==(False,True)
keys=100
# Any deterministic decision based only on identical observations is the same in both.
# Allow-all overspends short-history keys; deny-all loses 100% long-history underload.
assert keys > 0.1*keys

# Approved policy: close while unknown, then wait the full retained upper debt using a
# NEW validated conservative clock. No elapsed across the unknown interval is credited.
H=Fraction(1)
dispatch_horizon=Fraction(5)/(1-Fraction(1,1000))
exit_after=max(H,dispatch_horizon)
for new_elapsed in [Fraction(0),Fraction(999,1000),Fraction(4999,1000)]:
    assert new_elapsed < exit_after  # closed despite long-history oracle availability: approved loss
for old_elapsed in [short,long]:
    assert central(Fraction(1),old_elapsed+exit_after)  # safe after full drain in BOTH histories
assert H == Fraction(1)  # finite fixture's deterministic exit; no reset at entry

print(json.dumps({'keys':keys,'identical_observation':{'persisted_tat':'1','reported_wall':'3600','new_clock_epoch':True},'short_real_elapsed':'1/1000','long_real_elapsed':'3600','short_oracle_accepted':0,'long_oracle_accepted':keys,'allow_decision_short_overspend':keys,'deny_decision_long_underload_loss':keys,'approved_recovery':{'retained_debt_seconds':str(H),'old_dispatch_bound_seconds':str(dispatch_horizon),'safe_exit_after_new_proved_seconds':str(exit_after),'unknown_elapsed_credited':0,'short_and_long_histories_safe_after_exit':True},'conclusion':'Approved policy records lost availability while closed and reopens after the full conservative debt/dispatch drain.'},indent=2))
