import { timeAgo } from "./format";

const DAY = 86_400;

test("timeAgo never says '1 years ago' just past 24 months", () => {
  expect(timeAgo(0, 719 * DAY)).toBe("23 months ago");
  expect(timeAgo(0, 720 * DAY)).toBe("2 years ago");
  expect(timeAgo(0, 729 * DAY)).toBe("2 years ago");
  expect(timeAgo(0, 1095 * DAY)).toBe("3 years ago");
});
