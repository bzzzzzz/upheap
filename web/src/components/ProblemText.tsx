import { ApiProblem } from "../api/client";
import { RequestId } from "./RequestId";

/** What to tell the user when an edit didn't reach the server, by `code`. Shared with the item messages. */
export const NETWORK_EDIT_MESSAGES: Record<string, string> = {
  offline: "You're offline, so this wasn't saved.",
  unreachable: "Couldn't reach the server, so this wasn't saved.",
};

/** What a person the organisation's provider has deactivated is told, signing in with a password or the provider. */
export const ACCOUNT_DEACTIVATED =
  "Your organisation has turned off your access to Upheap. Ask your administrator to turn it back on.";

/** What a person whose account whoever runs the server turned off is told, signing in with a password. */
export const ACCOUNT_TURNED_OFF = "Whoever runs this server has turned off your account.";

/**
 * What to tell the user for problem codes they can act on, by `code`, or by `code.field` where the field changes the
 * words. Anything else shows the server's title.
 */
const MESSAGES: Record<string, string> = {
  last_admin: "A team needs an admin. Make someone else an admin first.",
  version_conflict: "Someone else changed this. It now shows their version.",
  user_not_found: "That user no longer exists.",
  user_unconfirmed: "This person hasn't confirmed their address yet. Send them an invite link instead.",
  unconfirmed_team_member:
    "Your account is already in a team, so its address can't change before you confirm it. Confirm it from the mail we sent.",
  heap_archived: "This heap is archived, so it can't be changed. Unarchive it first.",
  field_empty: "A name can't be empty.",
  saved_view_archived: "Someone archived this view, so it can't be changed.",
  parameter_name_taken: "This heap already has a parameter with that name.",
  option_label_taken: "Two options can't have the same label.",
  options_mismatch: "Someone changed the options meanwhile. They now show the latest version.",
  replacement_required: "Pick another option in use for the items to switch to.",
  parameter_in_use: "Open items still have a value for this parameter. Clear their values first.",
  parameter_archived: "Someone archived this parameter, so it can't be changed.",
  weight_out_of_range: "The weight goes from 0 to 100.",
  too_many_options: "A parameter can have at most 50 options.",
  handle_taken: "That's taken. Pick another.",
  invalid_handle: "Use lowercase letters, digits and single dashes, starting with a letter.",
  personal_team: "A personal team is yours alone, so nobody can join it and its link stays the same.",
  // The sign-in and create-account form. The problems don't carry the limits, so the 10-character minimum is today's
  // `PASSWORD_MIN_CHARS` (domain::user), as the form's hint says.
  email_taken: "There's already an account with this email. Sign in instead.",
  email_invalid: "That doesn't look like an email address.",
  "field_empty.email": "Enter your email address.",
  "field_empty.login": "Enter your email or username.",
  "field_empty.password": "Enter your password.",
  "field_too_long.display_name": "That name is too long.",
  password_too_short: "Use at least 10 characters.",
  password_too_long: "That password is too long.",
  invalid_credentials: "That email or username and password don't match an account.",
  registration_closed: "This server isn't taking new accounts.",
  account_deactivated: ACCOUNT_DEACTIVATED,
  account_turned_off: ACCOUNT_TURNED_OFF,
  // The Password card on Account. An empty new password has its own words in the card.
  "field_empty.current_password": "Enter your current password.",
  wrong_password: "That isn't your current password.",
  // The heap's Links card. An address is also a run's or review's link, so its words are generic.
  "field_empty.url": "An address can't be empty.",
  "invalid_fields.url": "An address must start with https:// or http://.",
  "field_empty.link_name": "Each link needs a name.",
  "field_too_long.link_name": "A link name can have at most 200 characters.",
  "field_not_single_line.link_name": "A link name must be one line.",
  duplicate_link_name: "Two links have the same name.",
  // The Command line card's token form.
  "invalid_fields.name": "Use at most 64 characters, without line breaks.",
  // Connecting a client such as the CLI (the consent page). The client built the link, so the fix is to run its
  // sign-in again, or to use one this server knows.
  client_unknown: "This app isn't one this server knows, so it can't be connected.",
  redirect_uri_invalid:
    "This app asked to send your sign-in somewhere other than this computer, so it can't be connected.",
  response_type_unsupported: "This sign-in link asks for something this server doesn't do. Start the sign-in again.",
  code_challenge_invalid: "This sign-in link is incomplete. Start the sign-in again from the terminal.",
  code_challenge_method_unsupported: "This sign-in link uses a check this server doesn't accept. Update the app.",
  state_missing: "This sign-in link is incomplete. Start the sign-in again from the terminal.",
  ...NETWORK_EDIT_MESSAGES,
};

export function problemMessage(error: Error): string {
  const message =
    (error instanceof ApiProblem && (MESSAGES[`${error.code}.${error.field}`] ?? MESSAGES[error.code])) ||
    error.message;
  // A handle the server would take, such as `my-team` for `My-Team`.
  return error instanceof ApiProblem && error.hint ? `${message} Try “${error.hint}”.` : message;
}

/** `className` is the text colour, which a page in the design tokens sets. */
export function ProblemText({
  error,
  className = "text-red-700 dark:text-red-400",
}: {
  error: Error | null;
  className?: string;
}) {
  if (!error) return null;
  return (
    <>
      <p role="alert" className={`basis-full text-sm ${className}`}>
        {problemMessage(error)}
      </p>
      <RequestId error={error} />
    </>
  );
}
