import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Tab, TabList, TabPanel, Tabs, type Key } from "react-aria-components";

import { apiUrl } from "../api/address";
import { ApiProblem } from "../api/client";
import { useOidcProvider, useRegister, useRegistrationOptions, useSignIn, type Registered } from "../api/queries/auth";
import { usePasswordResetOptions, useRequestPasswordReset } from "../api/queries/passwordReset";
import { BASE } from "../basePath";
import { Field } from "../components/Field";
import { Logo } from "../components/Logo";
import { OperatorContact } from "../components/OperatorContact";
import { ACCOUNT_DEACTIVATED, ACCOUNT_TURNED_OFF, problemMessage } from "../components/ProblemText";
import { RequestId } from "../components/RequestId";
import { CheckMail, type CheckMailCause } from "./CheckMail";
import { Saving } from "../components/Saving";

export type Mode = "sign_in" | "register";
/** The form's inputs, named as the API names them, so a problem's `field` says which one it's about. */
type FieldName = "display_name" | "username" | "email" | "login" | "password";
type Values = Record<FieldName, string>;

const FIELDS: Record<Mode, readonly FieldName[]> = {
  sign_in: ["login", "password"],
  register: ["display_name", "username", "email", "password"],
};

/** Create account's footnote, which the username step after a provider sign-in has too. */
export const REGISTER_NOTE = "You'll start in your own heap. Teams come next.";

/** Sign in's footnote on a server with registration closed and no provider. */
const CLOSED_NOTE = "New accounts need an invite link from a team's admin.";

/** The Username field's hint, as sign-up and the username step say it. */
export const USERNAME_HINT = "Lowercase letters, digits and dashes. It's in your links, and can't be changed later.";

/**
 * The line a refused sign-in through the provider gets above the card's button, from the `sign_in_error` code the
 * server sent the browser back with; nothing for a code that isn't known. `login` is the address of the account that
 * has the provider's email, which `email_taken` names. `passwordSignIn` is whether the server lets local accounts
 * sign in with a password, which changes what `email_taken` says.
 */
function refusalLine(
  code: string | undefined,
  label: string,
  login: string | undefined,
  passwordSignIn: boolean,
): string | undefined {
  switch (code) {
    case "email_taken":
      // With passwords off the account can't sign in at all, so only whoever runs the server can help.
      if (!passwordSignIn) {
        return `An account with that email already exists and can't sign in through ${label}. Ask whoever runs this server.`;
      }
      return login ? `An account with ${login} exists. Sign in with its password below.` : undefined;
    case "email_unverified":
      return `${label} didn't share a verified email address, which Upheap needs.`;
    case "provider_refused":
      return `${label} didn't sign you in. Try again.`;
    case "sign_in_expired":
      return "That sign-in took too long. Try again.";
    case "provider_unreachable":
      return `${label} can't be reached right now. Try again in a minute.`;
    case "account_deactivated":
      return ACCOUNT_DEACTIVATED;
    case "account_turned_off":
      return ACCOUNT_TURNED_OFF;
    default:
      return undefined;
  }
}

/** What Create account sends. */
type RegisterBody = { email: string; username: string; display_name: string; password: string };

/**
 * A request that creates an account, which the invite page uses in place of `useRegister`. It moves on by itself when
 * the account is signed in, where `onSignedIn` is for the default request. `onConfirmationSent` is called instead,
 * with the address the link went to, when the server has mail set up and nobody is signed in.
 */
export type RegisterRequest = {
  mutate: (body: RegisterBody, onConfirmationSent: (email: string) => void) => void;
  error: Error | null;
  isPending: boolean;
  reset: () => void;
};

/**
 * Sign in, or create an account (S-sign-in, S-register): a card on a wide screen (WideSignIn), the bare form on a
 * phone (PhoneSignIn). `notice` says where a link the user followed while signed out leads.
 *
 * The invite page (ux.md, Invite page) uses the same switch and forms, changed through the optional props: `header`
 * above the switch, `initialMode` (Create account comes first in the switch when it starts selected), its own
 * `register` request, and Create account's submit label (`registerLabel`) and footnote (`registerNote`).
 *
 * When the server has a provider, a button to sign in through it comes first (ux.md, Sign in and create account).
 * `providerRedirect` is the app path the provider sign-in returns to. A refused one comes back to the sign-in page
 * with `refusal` set to the server's code: the line says why, and `initialLogin` is the address `email_taken` carries,
 * which fills "Email or username" with the password next to type.
 *
 * When the server signs in through its provider only (`password_sign_in` off), the card holds the header, the
 * notice, the refusal line and the provider button, and nothing else. While the provider or the server's registration
 * setting is loading, it holds the header and the notice only.
 *
 * When the server signs people in from a sign-on proxy's header (`proxy`), the card holds the header, the notice, a
 * line saying the single sign-on didn't sign the person in, the operator's contact and Try again, a link that loads
 * `providerRedirect` (or the start page) afresh, so the proxy signs the person in on the way; a request that still
 * lacks the header sends them back here. There is no form, switch or provider button.
 *
 * When the server has registration closed, the sign-in page (the one without a `register` request of its own) has no
 * switch and no Create account: the Sign in form shows alone, and without a provider (whose first sign-in makes an
 * account) a footnote says accounts come with an invite link. A failed read of the setting shows the switch. A
 * sign-in the server throttles counts down in its error line and holds the button until the wait ends
 * (`useRetryCountdown`).
 *
 * On a server with mail set up, Create account answers with no sign-in, and a sign-in with the right password for an
 * account that hasn't confirmed its address is refused: either way the card shows Check your mail (`CheckMail`) in
 * place of the forms, with Send it again and Change it for a mistyped address.
 */
export function AuthPage({
  notice,
  header,
  initialMode = "sign_in",
  register: registerOverride,
  registerLabel = "Create account",
  registerNote = REGISTER_NOTE,
  providerRedirect,
  refusal,
  initialLogin,
  onSignedIn,
}: {
  notice?: string;
  header?: ReactNode;
  initialMode?: Mode;
  register?: RegisterRequest;
  registerLabel?: string;
  registerNote?: string;
  providerRedirect?: string | undefined;
  refusal?: string | undefined;
  initialLogin?: string | undefined;
  onSignedIn: () => void;
}) {
  const providerQuery = useOidcProvider();
  const provider = providerQuery.data;
  const registrationQuery = useRegistrationOptions();
  // The invite page (it passes `register`) keeps Create account on a closed server: its link makes the account.
  const registrationClosed = registerOverride === undefined && registrationQuery.data?.open === false;
  // Gone once a form is submitted. A new `refusal` in the address is a new sign-in, which comes with a new page.
  const [refusalShown, setRefusalShown] = useState(true);
  const refusalText =
    refusalShown && provider
      ? refusalLine(refusal, provider.label, initialLogin, provider.password_sign_in)
      : undefined;
  const carriesLogin = refusal === "email_taken" && initialLogin !== undefined;
  const [mode, setMode] = useState<Mode>(initialMode);
  // Set once the server wants the address confirmed first, with the login and password to send the sign-in again.
  const [checkMail, setCheckMail] = useState<{ cause: CheckMailCause; login: string; password: string }>();
  // After "Sign in instead", the password is the next thing to type: the address is already carried over.
  const [focusPassword, setFocusPassword] = useState(carriesLogin);
  // Kept across the switch, so an email typed under Sign in stays for Create account; the password isn't.
  const [values, setValues] = useState<Values>({
    display_name: "",
    username: "",
    email: "",
    login: carriesLogin ? (initialLogin ?? "") : "",
    password: "",
  });
  // Here rather than in the form, which the switch unmounts: a submit's navigation must outlive it.
  const signIn = useSignIn();
  const defaultRegister = useRegister();
  const register: RegisterRequest = registerOverride ?? {
    mutate: (body, onConfirmationSent) =>
      defaultRegister.mutate(body, {
        onSuccess: (registered: Registered) =>
          registered.kind === "signed_in" ? onSignedIn() : onConfirmationSent(registered.email),
      }),
    error: defaultRegister.error,
    isPending: defaultRegister.isPending,
    reset: defaultRegister.reset,
  };
  const pending = signIn.isPending || register.isPending;
  const selectMode = (key: Key) => {
    setMode(key === "register" ? "register" : "sign_in");
    // Each form starts clean. A sign-in password, perhaps mistyped, mustn't become the new one.
    // An email address carries over between Sign in's "Email or username" and Create account's Email.
    setValues((current) => ({
      ...current,
      password: "",
      ...(key === "register" && current.email === "" && current.login.includes("@") && { email: current.login }),
      ...(key === "sign_in" && current.login === "" && { login: current.email }),
    }));
    signIn.reset();
    register.reset();
  };
  const form = (formMode: Mode) => (
    <AuthForm
      mode={formMode}
      mutation={formMode === "sign_in" ? signIn : register}
      submitLabel={formMode === "register" ? registerLabel : undefined}
      // With a provider, its first sign-in makes an account even on a closed server, so the footnote would be wrong.
      note={formMode === "register" ? registerNote : registrationClosed && !provider ? CLOSED_NOTE : undefined}
      focusPassword={focusPassword}
      onSignInInstead={() => {
        setFocusPassword(true);
        selectMode("sign_in");
      }}
      onSubmit={() => {
        setRefusalShown(false);
        return formMode === "sign_in"
          ? signIn.mutate(
              { login: values.login, password: values.password },
              {
                onSuccess: onSignedIn,
                onError: (problem) => {
                  if (problem instanceof ApiProblem && problem.code === "email_not_confirmed") {
                    setCheckMail({ cause: { kind: "refused" }, login: values.login, password: values.password });
                  }
                },
              },
            )
          : register.mutate(
              {
                display_name: values.display_name,
                username: values.username,
                email: values.email,
                password: values.password,
              },
              (email) =>
                setCheckMail({
                  cause: { kind: "created", email },
                  login: values.email,
                  password: values.password,
                }),
            );
      }}
      values={values}
      onChange={(name, value) => setValues((current) => ({ ...current, [name]: value }))}
    />
  );

  const intro = (
    <>
      {header}
      {notice && <p className="rounded-[10px] bg-accent-soft px-3 py-2.5 text-sm text-accent-ink">{notice}</p>}
      {refusalText && (
        <p role="alert" className="text-[13px] font-medium text-overdue-ink max-sm:text-sm">
          {refusalText}
        </p>
      )}
      {refusalText &&
        ((refusal === "email_taken" && !provider?.password_sign_in) || refusal === "account_turned_off") && (
          <OperatorContact className="text-sm text-ink-soft" />
        )}
    </>
  );
  // Until the server says how it signs in and whether it takes registrations, neither the forms nor the button: a
  // provider-only server mustn't flash the password form, nor a closed one the switch. The invite page doesn't use
  // the registration setting, so it doesn't wait for it. A failed read isn't pending, so the forms show then, and the
  // page is never left empty.
  if (providerQuery.isPending || (registerOverride === undefined && registrationQuery.isPending)) {
    return <AuthCard>{intro}</AuthCard>;
  }
  if (provider?.proxy) {
    return (
      <AuthCard>
        {intro}
        <p className="text-sm text-ink-soft">
          This server signs you in through your organisation's single sign-on, which didn't sign you in. Try again, or
          ask whoever runs this server.
        </p>
        <OperatorContact className="text-sm text-ink-soft" />
        {/* A page load, not a move inside the app: only a load sends the proxy through its own sign-in again. */}
        <a href={`${BASE}${providerRedirect ?? "/"}`} className={authButtonClass}>
          Try again
        </a>
      </AuthCard>
    );
  }
  if (checkMail) {
    return (
      <AuthCard>
        <CheckMail
          cause={checkMail.cause}
          login={checkMail.login}
          password={checkMail.password}
          onSignedIn={onSignedIn}
        />
      </AuthCard>
    );
  }
  if (provider && !provider.password_sign_in) {
    return (
      <AuthCard>
        {intro}
        <ProviderButton label={provider.label} redirect={providerRedirect} />
      </AuthCard>
    );
  }

  return (
    <AuthCard>
      {intro}
      {provider && (
        <>
          <ProviderButton label={provider.label} redirect={providerRedirect} />
          <Or />
        </>
      )}
      {/* Tabs, as the switch picks which form shows below it, and arrow keys move between the two. */}
      {/* Held while a submit is pending, so its result lands on the form that sent it. */}
      {registrationClosed ? (
        form("sign_in")
      ) : (
        <Tabs
          selectedKey={mode}
          isDisabled={pending}
          onSelectionChange={(key) => {
            setFocusPassword(false);
            selectMode(key);
          }}
        >
          <TabList
            aria-label="Sign in or create account"
            className="flex gap-1 rounded-xl bg-sunken p-[3px] sm:rounded-[10px]"
          >
            {/* A link that invites someone to a team opens with Create account, so it comes first. */}
            {initialMode === "register" ? [registerTab, signInTab] : [signInTab, registerTab]}
          </TabList>
          <TabPanel id="sign_in" className="mt-4">
            {form("sign_in")}
          </TabPanel>
          <TabPanel id="register" className="mt-4">
            {form("register")}
          </TabPanel>
        </Tabs>
      )}
    </AuthCard>
  );
}

/**
 * The page sign-in and its neighbours (connecting the CLI) sit on: a 380 px card under the Upheap mark on a wide
 * screen, the bare page on a phone.
 */
export function AuthCard({ children }: { children: ReactNode }) {
  return (
    <main className="min-h-dvh bg-surface px-5 pt-[72px] pb-4 sm:bg-canvas sm:px-4 sm:pt-16">
      <div className="flex flex-col gap-4 sm:mx-auto sm:w-[380px] sm:rounded-2xl sm:border sm:border-line sm:bg-surface sm:p-7">
        <h1 className="flex items-center gap-2 text-lg font-semibold sm:text-base">
          <Logo className="size-6 text-accent sm:size-[22px]" />
          Upheap
        </h1>
        {children}
      </div>
    </main>
  );
}

/** The card's main button: 52 px on a phone, 44 px beyond. A link styled as one adds `flex items-center justify-center`. */
export const authButtonClass =
  "flex h-[52px] w-full items-center justify-center gap-2 rounded-[14px] bg-ink text-base font-semibold text-surface disabled:not-aria-busy:opacity-40 sm:h-11 sm:rounded-[10px] sm:text-sm";

/**
 * Sign in through the provider. A plain link: the browser leaves for the provider and comes back to the callback,
 * which is no request of the app's.
 */
function ProviderButton({ label, redirect }: { label: string; redirect: string | undefined }) {
  const query = redirect === undefined ? "" : `?${new URLSearchParams({ redirect })}`;
  return (
    <a
      href={apiUrl(`/api/v1/auth/oidc/start${query}`)}
      className="flex h-[52px] w-full items-center justify-center rounded-[14px] border border-line-strong bg-surface text-base font-semibold text-ink sm:h-11 sm:rounded-[10px] sm:text-sm"
    >
      Sign in with {label}
    </a>
  );
}

/** The "or" rule that sets the provider button apart from the forms. */
function Or() {
  return (
    <div role="separator" className="flex items-center gap-3 text-xs text-muted">
      <span className="h-px flex-1 bg-line" />
      or
      <span className="h-px flex-1 bg-line" />
    </div>
  );
}

const tabClass =
  "flex h-10 flex-1 cursor-default items-center justify-center rounded-[10px] text-sm text-ink-soft sm:h-auto sm:rounded-lg sm:p-[7px] data-selected:bg-surface data-selected:font-semibold data-selected:text-ink data-selected:shadow-[0_1px_2px_rgba(0,0,0,0.08)]";

const signInTab = (
  <Tab key="sign_in" id="sign_in" className={tabClass}>
    Sign in
  </Tab>
);
const registerTab = (
  <Tab key="register" id="register" className={tabClass}>
    Create account
  </Tab>
);

function AuthForm({
  mode,
  mutation,
  submitLabel,
  note,
  focusPassword,
  onSignInInstead,
  onSubmit,
  values,
  onChange,
}: {
  mode: Mode;
  /** The form's request: its error and whether it's pending. */
  mutation: { error: Error | null; isPending: boolean; reset: () => void };
  /** What Create account's button says; the default is "Create account". */
  submitLabel?: string | undefined;
  /** The footnote under the button: Create account's, or Sign in's when registration is closed. */
  note?: string | undefined;
  /** Whether Password takes focus as the form shows, as after "Sign in instead". */
  focusPassword: boolean;
  /** Switches to Sign in, the email carried over: what a taken email offers. */
  onSignInInstead: () => void;
  onSubmit: () => void;
  values: Values;
  onChange: (name: FieldName, value: string) => void;
}) {
  const { error } = mutation;
  // A problem about one of this form's inputs shows under it; any other, above the button.
  const errorField = error instanceof ApiProblem ? FIELDS[mode].find((name) => name === error.field) : undefined;
  const formRef = useRef<HTMLFormElement>(null);
  const waitLeft = useRetryCountdown(mode === "sign_in" ? error : null, mutation.reset);
  // Asking for a reset link is its own request, with its own form (`ResetRequestForm`) beside this one.
  const resetRequest = useRequestPasswordReset();
  const [resetEmail, setResetEmail] = useState("");

  // After a failed submit, focus goes to the input the problem is about, once it shows the error.
  useEffect(() => {
    const input = errorField && formRef.current?.elements.namedItem(errorField);
    if (input instanceof HTMLInputElement) input.focus();
  }, [error, errorField]);

  // Once, as the form shows after "Sign in instead".
  useEffect(() => {
    if (!focusPassword) return;
    const input = formRef.current?.elements.namedItem("password");
    if (input instanceof HTMLInputElement) input.focus();
  }, [focusPassword]);

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    onSubmit();
  };

  const field = (name: FieldName) => ({
    name,
    value: values[name],
    error: errorField === name && error ? problemMessage(error) : undefined,
    onChange: (value: string) => {
      onChange(name, value);
      // Editing the input clears its own error.
      if (errorField === name) mutation.reset();
    },
  });

  return (
    <>
      {/* The server checks every input and says which one is wrong, so the browser's own bubbles stay out of the way. */}
      <form ref={formRef} onSubmit={submit} noValidate className="flex flex-col gap-4">
        {mode === "register" && (
          <Field label="Name" {...field("display_name")} autoComplete="name" autoCapitalize="words" required />
        )}
        {mode === "register" && (
          <Field
            label="Username"
            {...field("username")}
            hint={USERNAME_HINT}
            autoComplete="username"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            maxLength={39}
            required
          />
        )}
        {mode === "sign_in" ? (
          <Field
            label="Email or username"
            {...field("login")}
            autoComplete="username"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            required
          />
        ) : (
          <Field
            label="Email"
            {...field("email")}
            type="email"
            autoComplete="email"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            required
          />
        )}
        {mode === "register" &&
          errorField === "email" &&
          error instanceof ApiProblem &&
          error.code === "email_taken" && (
            <button
              type="button"
              onClick={onSignInInstead}
              className="-mt-2 self-start rounded-lg px-1 py-1.5 text-sm font-semibold text-accent-ink underline pointer-coarse:min-h-11"
            >
              Sign in instead
            </button>
          )}
        <Field
          label="Password"
          {...field("password")}
          hint={mode === "register" ? "At least 10 characters" : undefined}
          type="password"
          autoComplete={mode === "register" ? "new-password" : "current-password"}
          enterKeyHint="go"
          required
        />
        {mode === "sign_in" && (
          <ForgotPassword request={resetRequest} email={resetEmail} onEmailChange={setResetEmail} />
        )}
        {error && !errorField && (
          <>
            <p role="alert" className="text-[13px] font-medium text-overdue-ink max-sm:text-sm">
              {waitLeft === undefined ? problemMessage(error) : `Too many attempts. Try again in ${clock(waitLeft)}.`}
            </p>
            {error instanceof ApiProblem && error.code === "account_turned_off" && (
              <OperatorContact className="text-[13px] text-ink-soft max-sm:text-sm" />
            )}
            <RequestId error={error} />
          </>
        )}
        <button
          type="submit"
          disabled={mutation.isPending || waitLeft !== undefined}
          aria-busy={mutation.isPending || undefined}
          className={authButtonClass}
        >
          <Saving pending={mutation.isPending} />
          {mode === "sign_in" ? "Sign in" : (submitLabel ?? "Create account")}
        </button>
        {note && <p className="text-center text-xs text-muted">{note}</p>}
      </form>
      {/* Forms can't nest, so the reset's form sits here, and its field and button name it in their `form`. */}
      <form
        id={RESET_FORM_ID}
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          resetRequest.mutate({ email: resetEmail });
        }}
      />
    </>
  );
}

/** Seconds as M:SS. */
function clock(seconds: number): string {
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/**
 * The seconds left of the wait a `429 too_many_attempts` asks for, counting down from when the error arrived, or
 * `undefined` when `error` isn't one. At zero it calls `reset`, which clears the error.
 */
function useRetryCountdown(error: Error | null, reset: () => void): number | undefined {
  const retryAfter = error instanceof ApiProblem && error.code === "too_many_attempts" ? error.retryAfter : undefined;
  const [left, setLeft] = useState<number>();
  useEffect(() => {
    if (retryAfter === undefined) return;
    const deadline = Date.now() + retryAfter * 1000;
    const tick = () => {
      const seconds = Math.ceil((deadline - Date.now()) / 1000);
      if (seconds <= 0) reset();
      else setLeft(seconds);
    };
    const timer = setInterval(tick, 1000);
    return () => {
      clearInterval(timer);
      setLeft(undefined);
    };
  }, [error, retryAfter, reset]);
  // Until the first tick, the whole wait.
  return retryAfter === undefined ? undefined : (left ?? retryAfter);
}

const RESET_FORM_ID = "reset-request";

/**
 * "Forgot your password?" under Sign in's password (ux.md, Sign in and create account): a disclosure. When the server
 * mails reset links it holds an Email field and a button to send one; otherwise it says that whoever runs the server
 * can. The field and button belong to the form `AuthForm` renders beside the sign-in form, so Enter in the field
 * sends the reset and never the sign-in.
 */
function ForgotPassword({
  request,
  email,
  onEmailChange,
}: {
  request: {
    mutate: (body: { email: string }) => void;
    error: Error | null;
    isPending: boolean;
    isSuccess: boolean;
    reset: () => void;
  };
  email: string;
  onEmailChange: (value: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const byMail = usePasswordResetOptions().data?.by_mail === true;
  const { error } = request;
  const emailProblem = error instanceof ApiProblem && error.field === "email" ? error : undefined;
  return (
    <div className="-mt-2 flex flex-col items-start gap-1">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
        className="rounded-lg px-1 py-1.5 text-sm font-semibold text-accent-ink underline pointer-coarse:min-h-11"
      >
        Forgot your password?
      </button>
      {open && !byMail && (
        <>
          <p className="text-sm text-ink-soft">Whoever runs this Upheap server can send you a reset link.</p>
          <OperatorContact className="text-sm text-ink-soft" />
        </>
      )}
      {open && byMail && (
        <div className="flex w-full flex-col gap-2">
          <Field
            label="Email"
            form={RESET_FORM_ID}
            name="reset_email"
            value={email}
            error={emailProblem ? problemMessage(emailProblem) : undefined}
            onChange={(value) => {
              onEmailChange(value);
              if (emailProblem) request.reset();
            }}
            type="email"
            autoComplete="email"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            required
          />
          <button
            type="submit"
            form={RESET_FORM_ID}
            disabled={request.isPending}
            aria-busy={request.isPending || undefined}
            className="inline-flex h-11 items-center gap-2 self-start rounded-[10px] border border-line-strong bg-surface px-4 text-sm font-semibold text-ink disabled:not-aria-busy:opacity-40 pointer-coarse:min-h-11"
          >
            <Saving pending={request.isPending} />
            Send me a link
          </button>
          {error && !emailProblem && (
            <>
              <p role="alert" className="text-[13px] font-medium text-overdue-ink max-sm:text-sm">
                {problemMessage(error)}
              </p>
              <RequestId error={error} />
            </>
          )}
          {request.isSuccess && (
            <p role="status" className="text-sm text-ink-soft">
              If an account uses that address, a link is on its way. It works for an hour.
            </p>
          )}
        </div>
      )}
    </div>
  );
}
