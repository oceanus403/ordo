// SPDX-License-Identifier: AGPL-3.0-only

import type { Minute, PertDuration } from './types';

export const DAY_MIN = 1440;
export const WEEK_MIN = 7 * DAY_MIN;

export const DAY_NAMES = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const;
export const DAY_FULL_NAMES = [
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
  'Sunday',
] as const;

export function dayOf(min: Minute): number {
  return Math.max(0, Math.min(6, Math.floor(min / DAY_MIN)));
}

export function workspaceDate(day: number): Date {
  const date = new Date();
  date.setDate(date.getDate() + day - (date.getDay() + 6) % 7);
  return date;
}

export function minuteOfDay(min: Minute): number {
  const m = min % DAY_MIN;
  return m < 0 ? m + DAY_MIN : m;
}

export function formatClock(minOfDay: Minute): string {
  const clamped = ((Math.round(minOfDay) % DAY_MIN) + DAY_MIN) % DAY_MIN;
  const h = Math.floor(clamped / 60);
  const m = clamped % 60;
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}`;
}

export function formatDayTime(min: Minute): string {
  return `${DAY_NAMES[dayOf(min)]} ${formatClock(minuteOfDay(min))}`;
}

export function formatRange(start: Minute, end: Minute): string {
  return `${formatClock(minuteOfDay(start))}–${formatClock(minuteOfDay(end))}`;
}

export function formatDuration(minutes: Minute): string {
  const rounded = Math.max(0, Math.round(minutes));
  const h = Math.floor(rounded / 60);
  const m = rounded % 60;
  if (h === 0) return `${m}m`;
  if (m === 0) return `${h}h`;
  return `${h}h ${m}m`;
}

export function expectedPertMinutes(d: PertDuration): Minute {
  return Math.max(5, Math.round((d.optimistic + 4 * d.likely + d.pessimistic) / 6));
}

export function parseClockToMinutes(value: string): Minute {
  const [hStr, mStr] = value.split(':');
  const h = Number.parseInt(hStr ?? '0', 10);
  const m = Number.parseInt(mStr ?? '0', 10);
  if (Number.isNaN(h) || Number.isNaN(m)) return 0;
  return Math.max(0, Math.min(DAY_MIN, h * 60 + m));
}

export function makeMinute(dayIndex: number, clockStr: string): Minute {
  return Math.max(0, Math.min(6, dayIndex)) * DAY_MIN + parseClockToMinutes(clockStr);
}

export function formatWeekMask(mask: number): string {
  if ((mask & 0x7f) === 0x7f) return 'Every day';
  if ((mask & 0x7f) === 0x1f) return 'Weekdays';
  if ((mask & 0x7f) === 0x60) return 'Weekends';
  return DAY_NAMES.filter((_, i) => (mask & (1 << i)) !== 0).join(', ');
}
