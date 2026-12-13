// The "Teams you blocked" card on Account: the teams the user left and asked not to be added to again, each with a way
// to lift the block (ux.md, Teams you blocked).
import { useRef, useState } from "react";

import { useLiftTeamBlock, useTeamBlocks } from "../api/queries/teams";
import { compactButtonClass } from "./buttons";
import { ProblemText } from "./ProblemText";
import { Saving } from "./Saving";
import { useFocusAfterRender } from "./useFocusAfterRender";

export function TeamBlocksSection() {
  const blocks = useTeamBlocks();
  const lift = useLiftTeamBlock();
  const heading = useRef<HTMLHeadingElement>(null);
  const focusAfterRender = useFocusAfterRender();
  /** What was just lifted: "Unblocked Rota. Its admins can add you again." Keeps the card on screen once the list is empty. */
  const [notice, setNotice] = useState<string | null>(null);

  if (!blocks.error && !blocks.data?.length && notice === null) return null;
  return (
    <section aria-labelledby="team-blocks" className="rounded-[14px] border border-line bg-surface p-5">
      <h2 id="team-blocks" ref={heading} tabIndex={-1} className="text-base font-semibold">
        Teams you blocked
      </h2>
      {blocks.error && <ProblemText error={blocks.error} className="mt-3 text-overdue-ink" />}
      {blocks.data && blocks.data.length > 0 && (
        <>
          <p className="mt-1 text-sm text-ink-soft">
            You left these teams and asked not to be added again. Their admins can't add you while a team is here.
          </p>
          <ul className="mt-3">
            {blocks.data.map((block) => (
              <li key={block.team.id} className="border-t border-line py-3">
                <div className="flex flex-wrap items-center gap-3">
                  <div className="min-w-0 flex-1 basis-48">
                    <p className="text-sm font-medium break-words text-ink">{block.team.name}</p>
                    <p className="text-xs text-muted">Blocked {block.created_label}</p>
                  </div>
                  <button
                    type="button"
                    aria-label={`Unblock ${block.team.name}`}
                    disabled={lift.isPending}
                    aria-busy={(lift.isPending && lift.variables === block) || undefined}
                    onClick={() => {
                      lift.reset();
                      setNotice(null);
                      lift.mutate(block, {
                        onSuccess: () => {
                          setNotice(`Unblocked ${block.team.name}. Its admins can add you again.`);
                          // The row, and the button that had focus, are gone.
                          focusAfterRender(() => heading.current);
                        },
                      });
                    }}
                    className={compactButtonClass.bordered}
                  >
                    <Saving pending={lift.isPending && lift.variables === block} />
                    Unblock
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
      <ProblemText error={lift.error} className="mt-2 text-overdue-ink" />
      <div role="status">{notice !== null && <p className="mt-3 text-sm text-ink-soft">{notice}</p>}</div>
    </section>
  );
}
