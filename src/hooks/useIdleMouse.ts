import { useEffect, useRef, useState } from "react";

/**
 * Tracks pointer activity while `active` is true.
 * Reveals overlay controls on mouse movement/press and auto-hides them after `idleMs`.
 */
export function useIdleMouse(active: boolean, idleMs = 2500): boolean {
  const [visible, setVisible] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    const clearTimer = () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };

    if (!active) {
      clearTimer();
      setVisible(false);
      return;
    }

    const handleActivity = () => {
      setVisible(true);
      clearTimer();
      timerRef.current = window.setTimeout(() => {
        setVisible(false);
        timerRef.current = null;
      }, idleMs);
    };

    window.addEventListener("mousemove", handleActivity, { passive: true });
    window.addEventListener("mousedown", handleActivity, { passive: true });

    return () => {
      clearTimer();
      window.removeEventListener("mousemove", handleActivity);
      window.removeEventListener("mousedown", handleActivity);
    };
  }, [active, idleMs]);

  return visible;
}
