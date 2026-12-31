import { Button, PasswordInput, Select, Stepper, TextInput } from "@mantine/core";
import { IconBrandChrome, IconBrandEdge, IconBrandFirefox, IconCheck } from "@tabler/icons-react";
import { useEffect, useState, type FormEvent, type JSX } from "react";
import { useNavigate } from "react-router";
import { sizeText } from "@xdownloader/blocks/format.ts";
import { OfflineBanner, type Lost } from "@xdownloader/blocks/OfflineBanner.tsx";
import {
  dismissSetup,
  moduleTarget,
  useAdd,
  useCapabilities,
  useClients,
  useConnection,
  useCreateFirstUser,
  useModules,
  useRoots,
  useSetting,
  type Client,
  type Root,
} from "@xdownloader/data";
import { describeError } from "@xdownloader/design/errors";
import { useLanguage, useText } from "@xdownloader/design/i18n";
import { Page, Panel, Settings, Tag } from "@xdownloader/design/kit";
import { Message } from "@xdownloader/design/Message";
import {
  BROWSERS,
  TRY_URL,
  canJumpToStep,
  extensionClient,
  isGuideDone,
  isOffline,
  isRemoteSetup,
  mapSetupError,
  pickDefaultRoot,
  rootById,
  shouldSaveRoot,
  writableRoots,
  type BrowserName,
  type Step,
} from "./welcome-model.ts";
import "./Welcome.css";

const LIST = "/downloads";
const CORE = moduleTarget("core");

const BROWSER_ICON = {
  Chrome: IconBrandChrome,
  Edge: IconBrandEdge,
  Firefox: IconBrandFirefox,
} as const;

function Fault(p: { code: string | undefined; onDone(): void }): JSX.Element | null {
  const t = useText();
  if (p.code === undefined) {
    return null;
  }
  const found = describeError(p.code);
  const actions =
    p.code === "setup.done" ? (
      <Button variant="default" onClick={p.onDone}>
        {t("welcome.go_downloads")}
      </Button>
    ) : undefined;
  return (
    <Message tone="bad" icon={<span aria-hidden="true">!</span>} title={t(found.entry.title, found.values)} actions={actions}>
      {t(found.entry.text, found.values)}
    </Message>
  );
}

interface StepOneProps {
  name: string;
  password: string;
  code: string;
  remote: boolean;
  roots: readonly Root[];
  selectedRoot: string;
  disabled: boolean;
  nameError: string | undefined;
  passwordError: string | undefined;
  codeError: string | undefined;
  onName(next: string): void;
  onPassword(next: string): void;
  onCode(next: string): void;
  onRoot(next: string): void;
}

function folderHint(root: Root | undefined, t: ReturnType<typeof useText>, language: ReturnType<typeof useLanguage>): string {
  return root === undefined
    ? t("welcome.folder_empty")
    : t("welcome.free_space", { size: sizeText(root.free_bytes, language) });
}

function StepOne(p: StepOneProps): JSX.Element {
  const t = useText();
  const language = useLanguage();
  const currentRoot = rootById(p.roots, p.selectedRoot);
  const items = [
    {
      id: "name",
      label: t("welcome.name"),
      control: (
        <TextInput
          aria-label={t("welcome.name")}
          autoComplete="username"
          className="welcome-field"
          value={p.name}
          error={p.nameError}
          disabled={p.disabled}
          onChange={(event) => p.onName(event.currentTarget.value)}
        />
      ),
    },
    {
      id: "password",
      label: t("welcome.password"),
      hint: t(p.remote ? "welcome.password_hint_remote" : "welcome.password_hint_local"),
      control: (
        <PasswordInput
          aria-label={t("welcome.password")}
          autoComplete="new-password"
          className="welcome-field"
          value={p.password}
          error={p.passwordError}
          disabled={p.disabled}
          visibilityToggleButtonProps={{ "aria-label": t("welcome.toggle_password") }}
          onChange={(event) => p.onPassword(event.currentTarget.value)}
        />
      ),
    },
    ...(p.remote
      ? [
          {
            id: "code",
            label: t("welcome.code"),
            hint: t("welcome.code_hint"),
            control: (
              <TextInput
                aria-label={t("welcome.code")}
                inputMode="numeric"
                autoComplete="one-time-code"
                maxLength={6}
                className="welcome-field"
                value={p.code}
                error={p.codeError}
                disabled={p.disabled}
                onChange={(event) => p.onCode(event.currentTarget.value)}
              />
            ),
          },
        ]
      : []),
    {
      id: "folder",
      label: t("welcome.folder"),
      hint: folderHint(currentRoot, t, language),
      control: (
        <Select
          aria-label={t("welcome.folder")}
          className="welcome-field"
          data={p.roots.map((root) => ({ value: root.id, label: root.path }))}
          value={p.selectedRoot === "" ? null : p.selectedRoot}
          allowDeselect={false}
          disabled={p.disabled || p.roots.length === 0}
          onChange={(value) => p.onRoot(value as string)}
        />
      ),
    },
  ];
  return <Settings items={items} />;
}

function StepTwo(p: {
  clients: readonly Client[];
  browser: BrowserName | undefined;
  disabled: boolean;
  onBrowser(name: BrowserName): void;
}): JSX.Element {
  const t = useText();
  const connected = extensionClient(p.clients);
  return (
    <div className="stack">
      <p className="welcome-quiet">{t("welcome.extension_hint")}</p>
      <div className="acts">
        {BROWSERS.map((name) => {
          const Brand = BROWSER_ICON[name];
          return (
            <Button
              key={name}
              variant="default"
              disabled={p.disabled}
              leftSection={<Brand size={18} aria-hidden="true" />}
              onClick={() => p.onBrowser(name)}
            >
              {name}
            </Button>
          );
        })}
      </div>
      {p.browser !== undefined && (
        <p className="welcome-quiet" role="status">
          {t("welcome.extension_open", { browser: p.browser })}
        </p>
      )}
      <div role="status">
        {connected !== undefined ? (
          <Tag tone="good">
            <IconCheck size={14} aria-hidden="true" />
            {t("welcome.connected", { name: connected.name })}
          </Tag>
        ) : (
          <Tag>{t("welcome.waiting_extension")}</Tag>
        )}
      </div>
    </div>
  );
}

function StepThree(p: { disabled: boolean; onTry(): void }): JSX.Element {
  const t = useText();
  return (
    <div className="stack">
      <p className="welcome-quiet">{t("welcome.try_hint")}</p>
      <div className="acts">
        <Button disabled={p.disabled} onClick={p.onTry}>
          {t("welcome.try_button")}
        </Button>
      </div>
    </div>
  );
}

function GuideActions(p: { disabled: boolean; submit?: boolean; onBack?: () => void; onNext?: () => void }): JSX.Element {
  const t = useText();
  return (
    <div className="acts welcome-push">
      {p.onBack !== undefined && (
        <Button variant="default" disabled={p.disabled} onClick={p.onBack}>
          {t("welcome.back")}
        </Button>
      )}
      {p.submit === true && (
        <Button type="submit" disabled={p.disabled}>
          {t("welcome.next")}
        </Button>
      )}
      {p.onNext !== undefined && (
        <Button type="button" disabled={p.disabled} onClick={p.onNext}>
          {t("welcome.next")}
        </Button>
      )}
    </div>
  );
}

interface GuideBodyProps {
  step: Step;
  locked: boolean;
  stepOneLocked: boolean;
  stepOne: Omit<StepOneProps, "disabled">;
  clients: readonly Client[];
  browser: BrowserName | undefined;
  onSubmitStepOne(event: FormEvent): void;
  onBrowser(name: BrowserName): void;
  onTry(): void;
  onStep(next: Step): void;
}

function GuideBody(p: GuideBodyProps): JSX.Element {
  if (p.step === 0) {
    return (
      <form className="stack" onSubmit={p.onSubmitStepOne}>
        <StepOne {...p.stepOne} disabled={p.stepOneLocked} />
        <GuideActions disabled={p.stepOneLocked} submit />
      </form>
    );
  }
  if (p.step === 1) {
    return (
      <>
        <StepTwo clients={p.clients} browser={p.browser} disabled={p.locked} onBrowser={p.onBrowser} />
        <GuideActions disabled={p.locked} onBack={() => p.onStep(0)} onNext={() => p.onStep(2)} />
      </>
    );
  }
  return (
    <>
      <StepThree disabled={p.locked} onTry={p.onTry} />
      <GuideActions disabled={p.locked} onBack={() => p.onStep(1)} />
    </>
  );
}

function useWelcomeFlow() {
  const t = useText();
  const navigate = useNavigate();
  const capabilities = useCapabilities();
  const connection = useConnection();
  const roots = writableRoots(useRoots());
  const hasCore = useModules().some((module) => module.id === "core");
  const defaultRoot = useSetting<string>(CORE, "default_root", hasCore);
  const createFirstUser = useCreateFirstUser();
  const add = useAdd();

  const [step, setStep] = useState<Step>(0);
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [chosenRoot, setChosenRoot] = useState("");
  const [browser, setBrowser] = useState<BrowserName>();
  const [created, setCreated] = useState(false);
  const [forcedRemote, setForcedRemote] = useState(false);
  const [busy, setBusy] = useState(false);
  const [nameError, setNameError] = useState<string>();
  const [passwordError, setPasswordError] = useState<string>();
  const [codeError, setCodeError] = useState<string>();
  const [bannerError, setBannerError] = useState<string>();
  const [tryKey] = useState(() => crypto.randomUUID());

  const setupNeeded = capabilities?.capabilities.includes("setup.needed") ?? true;
  const off = isOffline(connection.state, setupNeeded);
  const remote = isRemoteSetup(capabilities, forcedRemote);
  const selectedRoot = pickDefaultRoot(roots, defaultRoot.value, chosenRoot);
  const clients = useClients(step === 1 && !off);
  const done = isGuideDone(capabilities, created);

  useEffect(() => {
    if (done) {
      void navigate(LIST, { replace: true });
    }
  }, [done, navigate]);

  const leave = () => {
    dismissSetup();
    void navigate(LIST);
  };

  function applySetupFailure(failureCode: string) {
    const mapped = mapSetupError(failureCode);
    if (mapped.field === "code") {
      setForcedRemote(true);
      setCodeError(t("welcome.code_wrong"));
    } else if (mapped.field === "password") {
      setPasswordError(t("error.password.weak.text"));
    } else {
      setBannerError(mapped.code);
    }
  }

  async function saveFolder(): Promise<boolean> {
    if (!shouldSaveRoot(selectedRoot, defaultRoot.value, defaultRoot.ready)) {
      return true;
    }
    const saved = await defaultRoot.save(selectedRoot);
    if (saved.kind === "saved") {
      return true;
    }
    setBannerError(saved.kind === "conflict" ? "revision.old" : saved.code);
    return false;
  }

  async function createAccount(): Promise<boolean> {
    if (created) {
      return true;
    }
    const trimmed = name.trim();
    if (trimmed === "") {
      setNameError(t("welcome.name_required"));
      return false;
    }
    const reply = await createFirstUser({ name: trimmed, password, ...(remote ? { code: code.trim() } : {}) });
    if (reply.kind === "failed") {
      applySetupFailure(reply.code);
      return false;
    }
    setPassword("");
    setCreated(true);
    return true;
  }

  async function submitStepOne(event: FormEvent) {
    event.preventDefault();
    setNameError(undefined);
    setPasswordError(undefined);
    setCodeError(undefined);
    setBannerError(undefined);
    setBusy(true);
    const ok = (await createAccount()) && (await saveFolder());
    setBusy(false);
    if (ok) {
      setStep(1);
    }
  }

  async function tryDownload() {
    setBusy(true);
    setBannerError(undefined);
    const added = await add({ url: TRY_URL }, tryKey);
    setBusy(false);
    if (added.kind === "added") {
      void navigate(LIST);
    } else {
      setBannerError(added.code);
    }
  }

  return {
    capabilities,
    connection,
    off,
    busy,
    step,
    created,
    bannerError,
    clients,
    browser,
    setBrowser,
    setStep,
    leave,
    submitStepOne,
    tryDownload,
    stepOne: {
      name,
      password,
      code,
      remote,
      roots,
      selectedRoot,
      nameError,
      passwordError,
      codeError,
      onName: (next: string) => {
        setName(next);
        setNameError(undefined);
      },
      onPassword: (next: string) => {
        setPassword(next);
        setPasswordError(undefined);
      },
      onCode: (next: string) => {
        setCode(next);
        setCodeError(undefined);
      },
      onRoot: setChosenRoot,
    },
  };
}

/** V08: First-run guide and first administrator creation (/setup). */
export function Welcome(): JSX.Element {
  const t = useText();
  const flow = useWelcomeFlow();
  const locked = flow.off || flow.busy;
  const pickStep = (next: number) => {
    if (canJumpToStep(next, flow.created, locked)) {
      flow.setStep(next as Step);
    }
  };
  return (
    <main className="welcome-main" data-ready={flow.capabilities !== undefined ? "" : undefined}>
      {flow.off && <OfflineBanner state={flow.connection.state as Lost} onRetry={flow.connection.retry} />}
      <Page
        title={t("welcome.title")}
        hint={t("welcome.hint")}
        actions={
          <Button variant="subtle" disabled={locked} onClick={flow.leave}>
            {t("welcome.later")}
          </Button>
        }
      >
        <Panel>
          <Stepper active={flow.step} onStepClick={pickStep} allowNextStepsSelect={flow.created && !flow.off} size="sm">
            <Stepper.Step label={t("welcome.step_account")} />
            <Stepper.Step label={t("welcome.step_browser")} />
            <Stepper.Step label={t("welcome.step_try")} />
          </Stepper>
          <Fault code={flow.bannerError} onDone={flow.leave} />
          <GuideBody
            step={flow.step}
            locked={locked}
            stepOneLocked={locked || flow.bannerError === "setup.done"}
            stepOne={flow.stepOne}
            clients={flow.clients}
            browser={flow.browser}
            onSubmitStepOne={(event) => void flow.submitStepOne(event)}
            onBrowser={flow.setBrowser}
            onTry={() => void flow.tryDownload()}
            onStep={flow.setStep}
          />
        </Panel>
      </Page>
    </main>
  );
}
