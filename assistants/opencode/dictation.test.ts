// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from 'bun:test'

import { spacedAt } from './dictation'

test('a dictation in an empty prompt is its words alone', () => {
  expect(spacedAt('', '', 'Fix the tests.')).toBe('Fix the tests.')
})

test('a dictation after what the user typed is spaced from it, and keeps it', () => {
  expect(spacedAt('I checked.', '', 'Fix the tests.')).toBe(' Fix the tests.')
  expect(spacedAt('I checked. ', '', 'Fix the tests.')).toBe('Fix the tests.')
})

test('a dictation in the middle is spaced from the words on either side', () => {
  expect(spacedAt('Look at this', ' and that', 'Fix the tests.')).toBe(' Fix the tests.')
  expect(spacedAt('Look at ', 'that', 'this')).toBe('this ')
})
