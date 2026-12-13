import type { ReactNode } from "react";
import { Switch as AriaSwitch } from "react-aria-components";

/**
 * A switch with its label after it: a track and a knob that slide, except under reduced motion. `className` adds the
 * caller's spacing and sizes; the target is as tall as it sets.
 */
export function Switch({
  isSelected,
  onChange,
  isReadOnly,
  className,
  children,
}: {
  isSelected: boolean;
  onChange: (isSelected: boolean) => void;
  /** Read-only, unlike disabled, keeps focus. */
  isReadOnly?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <AriaSwitch
      isSelected={isSelected}
      isReadOnly={isReadOnly}
      onChange={onChange}
      className={`group flex items-center gap-3 text-sm font-medium outline-none ${className ?? ""}`}
    >
      <span
        aria-hidden="true"
        className="flex h-6 w-10 shrink-0 items-center rounded-full bg-line-strong px-0.5 transition-colors group-data-[focus-visible]:outline-2 group-data-[focus-visible]:outline-offset-2 group-data-[focus-visible]:outline-accent group-data-[selected]:bg-accent motion-reduce:transition-none"
      >
        <span className="size-5 rounded-full bg-surface shadow-sm transition-transform group-data-[selected]:translate-x-4 motion-reduce:transition-none" />
      </span>
      {children}
    </AriaSwitch>
  );
}
