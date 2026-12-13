import { useNavigate } from "@tanstack/react-router";
import { useId } from "react";
import type { ItemOpening } from "../api/schema";
import { ToggleButton, ToggleButtonGroup } from "react-aria-components";

import { useSignOut } from "../api/queries/auth";
import { useMe, useSetItemOpening, useUpdateMe } from "../api/queries/me";
import { HistoryCard } from "../components/AccountHistory";
import { compactButtonClass } from "../components/buttons";
import { choiceButtonClass } from "../components/ChoiceButtons";
import { EmailCard } from "../components/EmailCard";
import { NameForm, type NameFormClasses } from "../components/NameForm";
import { NoPasswordCard, PasswordCard } from "../components/PasswordCard";
import { ProblemText } from "../components/ProblemText";
import { SignInsSection } from "../components/SignIns";
import { TeamBlocksSection } from "../components/TeamBlocks";
import { useTheme, type Theme } from "../components/theme";
import { leaveAfterSignOut } from "../signOutRedirect";
import { Saving } from "../components/Saving";

/** The display name form in the design tokens, its buttons the size of the Your data confirm's. */
const nameFormClasses: NameFormClasses = {
  input: "rounded-lg border border-line bg-surface px-2.5 py-2 text-sm text-ink pointer-coarse:min-h-11",
  save: compactButtonClass.primary,
  cancel: compactButtonClass.quiet,
  problem: "text-overdue-ink",
};

const themes: readonly { id: Theme; label: string }[] = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

const itemOpenings: readonly { id: ItemOpening; label: string }[] = [
  { id: "pane", label: "Beside the list" },
  { id: "full_screen", label: "Full screen" },
];

/**
 * The signed-in user's display name, which teammates see, their email address, their password, this browser's theme,
 * how items open, and where the CLI is signed in as them, and the history of their account.
 * Sign out is here rather than in the navigation, at the bottom, where the server allows it.
 */
export function AccountPage() {
  const { data: me } = useMe();
  const update = useUpdateMe();
  const signOut = useSignOut();
  const navigate = useNavigate();
  if (!me) return null;

  const { user } = me;
  const canChangeEmail = me.allowed_actions.includes("change_email");
  return (
    <main>
      <h1 className="mt-6 mb-4 text-[22px] font-semibold tracking-[-0.015em]">Account</h1>
      <div className="flex flex-col gap-6">
        <section aria-labelledby="profile" className="rounded-[14px] border border-line bg-surface p-5">
          <h2 id="profile" className="text-base font-semibold">
            Profile
          </h2>
          <dl className="mt-4 flex flex-col gap-4">
            <div>
              <dt className="mb-1.5 text-sm font-medium text-ink">Display name</dt>
              <dd className="flex">
                <NameForm
                  label="Display name"
                  value={user.display_name}
                  pending={update.isPending}
                  error={update.error}
                  onSave={(display_name) => update.mutate({ user, display_name })}
                  classes={nameFormClasses}
                />
              </dd>
            </div>
            {!canChangeEmail && (
              <div>
                <dt className="mb-1 text-sm font-medium text-ink">Email</dt>
                <dd className="text-sm break-words text-ink-soft">{user.email}</dd>
              </div>
            )}
          </dl>
        </section>
        {canChangeEmail && <EmailCard email={user.email} inputClass={nameFormClasses.input} />}
        {me.allowed_actions.includes("change_password") ? (
          <PasswordCard inputClass={nameFormClasses.input} />
        ) : (
          <NoPasswordCard />
        )}
        <AppearanceSection itemOpening={me.item_opening} />
        <TeamBlocksSection />
        {me.allowed_actions.includes("manage_sign_ins") && <SignInsSection />}
        <HistoryCard />
        {me.allowed_actions.includes("sign_out") && (
          <div className="flex flex-wrap items-center gap-3">
            <button
              type="button"
              disabled={signOut.isPending}
              aria-busy={signOut.isPending || undefined}
              onClick={() =>
                signOut.mutate(undefined, {
                  // The provider ends its session and sends the person back to /login; this page keeps nothing.
                  onSuccess: (signedOut) =>
                    leaveAfterSignOut(signedOut, undefined, () => void navigate({ to: "/login" })),
                })
              }
              className={compactButtonClass.borderedDanger}
            >
              <Saving pending={signOut.isPending} />
              Sign out
            </button>
            <ProblemText error={signOut.error} className="text-overdue-ink" />
          </div>
        )}
      </div>
    </main>
  );
}

/**
 * The theme for this browser, and how items open, which the account keeps on the server. Unlike ChoiceButtons,
 * pressing the picked button again keeps it: each has always one value, and System is the way back to none.
 */
function AppearanceSection({ itemOpening }: { itemOpening: ItemOpening }) {
  const [theme, setTheme] = useTheme();
  const setItemOpening = useSetItemOpening();
  const labelId = useId();
  const hintId = useId();
  const openingLabelId = useId();
  const openingHintId = useId();
  return (
    <section aria-labelledby="appearance" className="rounded-[14px] border border-line bg-surface p-5">
      <h2 id="appearance" className="text-base font-semibold">
        Appearance
      </h2>
      <div className="mt-4 flex flex-col gap-1.5">
        <span id={labelId} className="text-sm font-medium text-ink">
          Theme
        </span>
        <ToggleButtonGroup
          aria-labelledby={labelId}
          selectionMode="single"
          disallowEmptySelection
          selectedKeys={[theme]}
          onSelectionChange={(keys) => {
            const [picked] = [...keys];
            if (picked !== undefined) setTheme(String(picked) as Theme);
          }}
          className="grid max-w-xs auto-cols-fr grid-flow-col gap-1"
        >
          {themes.map((option) => (
            <ToggleButton
              key={option.id}
              id={option.id}
              // On each button: the group passes no `aria-describedby` on.
              aria-describedby={hintId}
              className={`${choiceButtonClass} rounded-lg`}
            >
              {option.label}
            </ToggleButton>
          ))}
        </ToggleButtonGroup>
        <span id={hintId} className="text-xs text-muted">
          System follows your device. Kept in this browser only.
        </span>
      </div>
      <div className="mt-4 flex flex-col gap-1.5">
        <span id={openingLabelId} className="text-sm font-medium text-ink">
          Open items
        </span>
        <ToggleButtonGroup
          aria-labelledby={openingLabelId}
          selectionMode="single"
          disallowEmptySelection
          selectedKeys={[itemOpening]}
          onSelectionChange={(keys) => {
            const [picked] = [...keys];
            if (picked !== undefined) setItemOpening.mutate(String(picked) as ItemOpening);
          }}
          className="grid max-w-xs auto-cols-fr grid-flow-col gap-1"
        >
          {itemOpenings.map((option) => (
            <ToggleButton
              key={option.id}
              id={option.id}
              aria-describedby={openingHintId}
              className={`${choiceButtonClass} rounded-lg`}
            >
              {option.label}
            </ToggleButton>
          ))}
        </ToggleButtonGroup>
        <span id={openingHintId} className="text-xs text-muted">
          On a tablet or a wide screen. A phone always shows the item as a sheet.
        </span>
        <ProblemText error={setItemOpening.error} className="text-overdue-ink" />
      </div>
    </section>
  );
}
