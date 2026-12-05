import { ApiProblem } from "../api/client";
import { NETWORK_EDIT_MESSAGES } from "./ProblemText";

/** Messages for the errors a change to an item can bring back, by code. */
const PROBLEM_MESSAGES: Record<string, string> = {
  version_conflict: "Someone else changed this item meanwhile. It now shows their version.",
  blocking_cycle: "That item already waits for this one, so it can't block it.",
  blocker_closed: "That item is closed, so nothing can wait for it.",
  blocker_not_in_heap: "That item isn't in this heap any more.",
  kind_change_not_allowed: "A task can't go back to a note.",
  stage_needs_task: "Only a task can be defined.",
  item_not_blocked: "This item isn't blocked any more.",
  item_closed: "This item is closed, so only its state can change.",
  option_not_in_parameter: "That option was archived meanwhile. Pick another one.",
  parameter_not_in_heap: "That parameter was archived meanwhile.",
  steps_need_task: "Only a task has steps. Make it a task first.",
  too_many_steps: "A task has at most 100 steps.",
  step_not_in_item: "That step isn't in this task any more.",
  too_many_questions: "This item has 100 questions, the most it can have.",
  too_many_comments: "An item has at most 200 comments.",
  question_answered: "Someone else replied to this question meanwhile.",
  question_withdrawn: "This question was withdrawn.",
  heap_not_agents: "Your agent doesn't take work from this heap.",
  turn_open: "Someone already sent this to an agent.",
  turn_not_stuck: "Someone else changed this meanwhile.",
  nothing_to_redo: "The agent's work changed meanwhile: there's nothing to send back.",
  pick_invalid: "That pick doesn't fit this question. Pick again.",
  heap_archived: "That heap was archived meanwhile.",
  heap_not_in_team: "You can't move items to that heap any more.",
  ...NETWORK_EDIT_MESSAGES,
  reopen_window_expired: "This item was closed more than a week ago, so it can't be reopened.",
};

/**
 * What to tell the user about a failed change to an item. A write refused because someone else's agent took the item
 * meanwhile (`item_held`) names them from the server's title ("Ben's agent has this item"); the item then reloads as
 * held, as every write fetches the heap's items again.
 */
export const itemProblem = (error: Error) =>
  error instanceof ApiProblem && error.code === "item_held"
    ? `${error.message} now.`
    : (error instanceof ApiProblem && PROBLEM_MESSAGES[error.code]) || error.message;
