import { useReducedMotion } from 'motion/react'
import { type CSSProperties, useState } from 'react'

import { cn } from '@/lib/utils'

/**
 * A number whose digits roll like an odometer when the value changes: down through the digits when the number
 * falls, up when it rises, each column a beat after the one to its right. It mounts at its value (a reopened chat
 * does not replay its history) and reduced motion swaps digits in place.
 *
 * Each column is a strip of 0–9 three times over; the middle band is home. A change moves to the nearest copy of
 * the new digit in the direction of travel, then quietly snaps back to the home band once the roll lands. Only
 * transform animates, so a roll never relayouts the panel.
 */
export function Odometer({ className, text, value }: { className?: string; text: string; value: number }) {
  const [last, setLast] = useState({ direction: 0, value })

  if (last.value !== value) {
    setLast({ direction: Math.sign(value - last.value), value })
  }

  const chars = [...text]

  return (
    <span aria-label={text} className={cn('deliverable-odometer', className)} role="img">
      {chars.map((char, index) => {
        // Keyed from the right, so the ones column stays the ones column when the number gains or loses a digit.
        const place = chars.length - index

        return /\d/.test(char) ? (
          <DigitColumn digit={Number(char)} direction={last.direction} key={`d${place}`} place={place} />
        ) : (
          <span aria-hidden="true" key={`s${place}`}>
            {char}
          </span>
        )
      })}
    </span>
  )
}

const HOME = 10

function DigitColumn({ digit, direction, place }: { digit: number; direction: number; place: number }) {
  const reduced = useReducedMotion()
  const [state, setState] = useState({ digit, moving: false, slot: HOME + digit })

  if (state.digit !== digit) {
    let slot = HOME + digit

    if (!reduced && direction !== 0) {
      slot = state.slot

      do {
        slot += direction < 0 ? -1 : 1
      } while (((slot % 10) + 10) % 10 !== digit)

      // A second change mid-roll can run off the strip; land it in place instead.
      if (slot < 0 || slot >= STRIP.length) {
        slot = HOME + digit
      }
    }

    setState({ digit, moving: slot !== HOME + digit, slot })
  }

  return (
    <span
      aria-hidden="true"
      className="deliverable-odometer-column"
      data-moving={state.moving ? '' : undefined}
      style={{ '--place': place, '--slot': state.slot } as CSSProperties}
    >
      <span
        className="deliverable-odometer-strip"
        onTransitionEnd={() => setState(current => ({ ...current, moving: false, slot: HOME + current.digit }))}
      >
        {STRIP.map((cell, index) => (
          <span key={index}>{cell}</span>
        ))}
      </span>
    </span>
  )
}

const STRIP = Array.from({ length: 30 }, (_, index) => index % 10)
