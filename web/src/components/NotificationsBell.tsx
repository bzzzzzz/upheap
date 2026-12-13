import { Link } from "@tanstack/react-router";
import { Bell } from "lucide-react";
import { useRef, useState } from "react";

import { useAcknowledgeAllNotifications, useAcknowledgeNotification, useNotifications } from "../api/queries/me";
import type { Notification } from "../api/schema";
import { Avatar } from "../pages/TeamPage";
import { compactButtonClass } from "./buttons";
import { PopoverSheet } from "./PopoverSheet";
import { ProblemText } from "./ProblemText";
import { useFocusAfterRender } from "./useFocusAfterRender";

const linkClass =
  "inline-flex items-center rounded text-[13px] font-medium text-accent-ink outline-none hover:underline focus-visible:outline-2 focus-visible:outline-accent max-sm:min-h-11 max-sm:text-[15px]";

/**
 * The bell (ux.md, Notifications): a button with a dot while any notification is unacknowledged, and the list it opens.
 * `className` is the button's look in its place: the sidebar's header, the rail, the phone's top bar. With `label` it
 * shows under the icon, as the rail's entries do.
 */
export function NotificationsBell({
  className,
  iconClass,
  label,
  placement,
}: {
  className: string;
  iconClass: string;
  label?: string;
  placement: "bottom start" | "end top" | "bottom end";
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const notifications = useNotifications();
  const acknowledgeAll = useAcknowledgeAllNotifications();
  const focusAfterRender = useFocusAfterRender();
  const unacknowledged = notifications.data?.unacknowledged ?? 0;

  return (
    <>
      <button
        ref={trigger}
        type="button"
        onClick={() => setOpen(true)}
        aria-label={unacknowledged > 0 ? `Notifications, ${unacknowledged} new` : "Notifications"}
        aria-haspopup="dialog"
        aria-expanded={open}
        className={`${className} relative outline-offset-2 focus-visible:outline-2 focus-visible:outline-accent`}
      >
        <span className="relative">
          <Bell aria-hidden="true" className={iconClass} />
          {unacknowledged > 0 && (
            <span
              data-testid="notifications-dot"
              className="absolute -top-px -right-0.5 size-2 rounded-full bg-accent ring-2 ring-sunken max-sm:ring-canvas"
            />
          )}
        </span>
        {label && <span className="max-w-full truncate">{label}</span>}
      </button>
      <PopoverSheet
        title="Notifications"
        triggerRef={trigger}
        isOpen={open}
        onClose={() => setOpen(false)}
        placement={placement}
        size="narrow"
        scrollBody
        action={
          unacknowledged > 0 && (
            <button
              type="button"
              disabled={acknowledgeAll.isPending}
              onClick={() => acknowledgeAll.mutate(undefined, { onSuccess: () => focusAfterRender(focusDialog) })}
              className={`${linkClass} px-1`}
            >
              Mark all seen
            </button>
          )
        }
      >
        <NotificationList close={() => setOpen(false)} focusAfterRender={focusAfterRender} />
      </PopoverSheet>
    </>
  );
}

/** The list's dialog, where focus goes when no row with an action is left. */
const focusDialog = () => document.querySelector<HTMLElement>('[role="dialog"][aria-label="Notifications"]');

function NotificationList({
  close,
  focusAfterRender,
}: {
  close: () => void;
  focusAfterRender: ReturnType<typeof useFocusAfterRender>;
}) {
  const { data, isPending, error } = useNotifications();
  const acknowledge = useAcknowledgeNotification();

  if (isPending && !data) return <p className="px-1 py-4 text-sm text-muted">Loading…</p>;
  if (!data) return <ProblemText error={error} className="text-overdue-ink" />;
  if (data.rows.length === 0) {
    return (
      <p className="px-1 py-4 text-sm text-muted">Nothing here yet. When someone adds you to a team, it shows here.</p>
    );
  }

  const seen = (row: Notification, index: number) => {
    // The next row still to see, else the nearest one above, whose first action takes focus once this one has moved
    // among the seen. Only unseen rows have actions.
    const unseen = (other: Notification) => other.acknowledged_at === null;
    const next = data.rows.slice(index + 1).find(unseen) ?? data.rows.slice(0, index).findLast(unseen);
    acknowledge.mutate(row.id, {
      onSuccess: () =>
        focusAfterRender(() =>
          next ? document.querySelector<HTMLElement>(`[data-notification="${next.id}"] :is(a, button)`) : focusDialog(),
        ),
    });
  };

  return (
    <div className="-mx-4 flex min-h-0 flex-1 flex-col sm:mx-0">
      <ul className="min-h-0 flex-1 overflow-y-auto">
        {data.rows.map((row, index) => (
          <NotificationRow
            key={row.id}
            row={row}
            close={close}
            onSeen={() => seen(row, index)}
            pending={acknowledge.isPending}
          />
        ))}
      </ul>
      {data.rows.some((row) => row.acknowledged_at !== null) && (
        <p className="border-t border-line bg-canvas px-3.5 py-2 text-xs text-muted">Seen ones stay here, greyed.</p>
      )}
    </div>
  );
}

function NotificationRow({
  row,
  close,
  onSeen,
  pending,
}: {
  row: Notification;
  close: () => void;
  onSeen: () => void;
  pending: boolean;
}) {
  const added = row.team_added;
  if (!added) return null;
  const unseen = row.acknowledged_at === null;
  const member = added.membership === "member";
  return (
    <li
      data-notification={row.id}
      className={`flex gap-2.5 border-b border-line px-3.5 py-3 text-sm max-sm:px-4 max-sm:py-3.5 max-sm:text-[15px] ${unseen ? "" : "opacity-60"}`}
    >
      <span
        aria-hidden="true"
        className={`mt-1.5 size-[7px] shrink-0 rounded-full bg-accent ${unseen ? "" : "invisible"}`}
      />
      <Avatar name={added.actor.display_name} id={added.actor.id} />
      <div className="min-w-0 flex-1">
        <p>
          <b className="font-semibold">{added.actor.display_name}</b> added you to{" "}
          <b className="font-semibold">{added.team.name}</b>
        </p>
        <p className="mt-0.5 text-xs text-muted max-sm:text-[13px]">
          {row.created_label}
          {added.membership === "left" && " · You left this team"}
          {added.membership === "removed" && " · You were removed"}
        </p>
        {unseen && (
          <div className="mt-2 flex flex-wrap items-center gap-x-3.5">
            {member && (
              <>
                <Link to="/teams/$team" params={{ team: added.team.slug }} onClick={close} className={linkClass}>
                  Open team
                </Link>
                <Link
                  to="/teams/$team"
                  params={{ team: added.team.slug }}
                  search={{ leave: 1 }}
                  onClick={close}
                  className={linkClass}
                >
                  Leave team…
                </Link>
              </>
            )}
            <button
              type="button"
              disabled={pending}
              onClick={onSeen}
              className={`${compactButtonClass.bordered} ml-auto py-0.5 text-[13px] max-sm:py-2 max-sm:text-[15px]`}
            >
              Seen
            </button>
          </div>
        )}
      </div>
    </li>
  );
}
