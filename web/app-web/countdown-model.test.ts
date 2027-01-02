import { expect, test } from "vitest";
import { COUNT_SECONDS, actionKey, countdownAddress, phaseOf, secondsLeft, untilOf } from "../views/plan/countdown-model.ts";

test("the countdown lasts sixty seconds from the moment it opens, or until the time in the address", () => {
  expect(COUNT_SECONDS).toBe(60);
  expect(untilOf(null, 1_000)).toBe(61_000);
  expect(untilOf("", 1_000)).toBe(61_000);
  expect(untilOf("abc", 1_000)).toBe(61_000);
  expect(untilOf("-5", 1_000)).toBe(61_000);
  expect(untilOf("31000", 1_000)).toBe(31_000);
  expect(countdownAddress(31_000)).toBe("/schedule/countdown?until=31000");
});

test("the seconds left are whole, never below zero and never above sixty", () => {
  expect(secondsLeft(61_000, 1_000)).toBe(60);
  expect(secondsLeft(61_000, 1_001)).toBe(60);
  expect(secondsLeft(61_000, 2_001)).toBe(59);
  expect(secondsLeft(61_000, 60_001)).toBe(1);
  expect(secondsLeft(61_000, 61_000)).toBe(0);
  expect(secondsLeft(61_000, 90_000)).toBe(0);
  expect(secondsLeft(900_000, 1_000)).toBe(60);
});

test("each choice of the schedule has its words, and nothing has none", () => {
  expect(actionKey("shut_down")).toBe("countdown.shut_down");
  expect(actionKey("sleep")).toBe("countdown.sleep");
  expect(actionKey("hibernate")).toBe("countdown.hibernate");
  expect(actionKey("quit")).toBe("countdown.quit");
  expect(actionKey("nothing")).toBeUndefined();
  expect(actionKey(undefined)).toBeUndefined();
  expect(actionKey("other")).toBeUndefined();
});

test("the phase is waiting until the choice is read, cancelled when it is nothing, and now when the time is up or pressed", () => {
  expect(phaseOf({ ready: false, when: undefined, seconds: 60, pressed: false })).toBe("waiting");
  expect(phaseOf({ ready: true, when: "nothing", seconds: 30, pressed: false })).toBe("cancelled");
  expect(phaseOf({ ready: true, when: undefined, seconds: 30, pressed: false })).toBe("cancelled");
  expect(phaseOf({ ready: true, when: "shut_down", seconds: 30, pressed: false })).toBe("counting");
  expect(phaseOf({ ready: true, when: "shut_down", seconds: 0, pressed: false })).toBe("now");
  expect(phaseOf({ ready: true, when: "sleep", seconds: 30, pressed: true })).toBe("now");
});
