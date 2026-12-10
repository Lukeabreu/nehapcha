<script lang="ts" module>
  export type Route = "home" | "macro" | "mobile" | "notifications" | "settings";

  export interface RuntimeInfo {
    version: string;
    platform: string;
  }
</script>

<script lang="ts">
  import type { Snippet } from "svelte";
  import { t, type Locale, type MessageKey } from "../i18n";
  import Logo from "./Logo.svelte";
  import StatusBadge from "./StatusBadge.svelte";

  let {
    route = "home",
    locale = "pt-BR",
    onNavigate,
    runtime = null,
    monitoring = false,
    children
  }: {
    route?: Route;
    locale?: Locale;
    onNavigate?: (route: Route) => void;
    runtime?: RuntimeInfo | null;
    monitoring?: boolean;
    children?: Snippet;
  } = $props();

  const items: { id: Route; labelKey: MessageKey; descriptionKey: MessageKey }[] = [
    { id: "home", labelKey: "nav.home", descriptionKey: "route.home.description" },
    { id: "macro", labelKey: "nav.macro", descriptionKey: "route.macro.description" },
    { id: "mobile", labelKey: "nav.mobile", descriptionKey: "route.mobile.description" },
    { id: "notifications", labelKey: "nav.notifications", descriptionKey: "route.notifications.description" },
    { id: "settings", labelKey: "nav.settings", descriptionKey: "route.settings.description" }
  ];

  let current = $derived(items.find((item) => item.id === route) ?? items[0]);
</script>

<div class="shell">
  <aside class="sidebar">
    <div class="brand">
      <Logo size={32} />
      <span class="brand-name">{t("app.name", locale)}</span>
    </div>

    <nav aria-label={t("nav.main", locale)}>
      <ul>
        {#each items as item (item.id)}
          <li>
            <button
              type="button"
              class="nav-item"
              aria-current={route === item.id ? "page" : undefined}
              onclick={() => onNavigate?.(item.id)}
            >
              <svg
                class="nav-icon"
                width="18"
                height="18"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
                focusable="false"
              >
                {#if item.id === "home"}
                  <path d="M3 10.5 12 3l9 7.5" />
                  <path d="M5.5 9v11h13V9" />
                {:else if item.id === "macro"}
                  <path d="M4 6h9M4 12h6M4 18h9" />
                  <path d="m17 8 4 4-4 4" />
                {:else if item.id === "mobile"}
                  <rect x="7" y="2" width="10" height="20" rx="2" />
                  <path d="M11 18h2" />
                {:else if item.id === "notifications"}
                  <path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9" />
                  <path d="M10 21h4" />
                {:else}
                  <path d="M4 7h10M18 7h2M4 17h2M10 17h10" />
                  <circle cx="16" cy="7" r="2" />
                  <circle cx="8" cy="17" r="2" />
                {/if}
              </svg>
              <span>{t(item.labelKey, locale)}</span>
            </button>
          </li>
        {/each}
      </ul>
    </nav>
  </aside>

  <div class="content">
    <header class="topbar">
      <StatusBadge
        label={t("status.monitoring", locale)}
        value={t(monitoring ? "status.active" : "status.inactive", locale)}
        tone={monitoring ? "active" : "neutral"}
      />
    </header>

    <main>
      <h1>{t(current.labelKey, locale)}</h1>
      {#if children}
        <p class="description">{t(current.descriptionKey, locale)}</p>
        {@render children()}
      {:else}
        <p class="description">{t(current.descriptionKey, locale)}</p>
        {#if route === "home" && runtime}
          <dl class="runtime">
            <div>
              <dt>{t("runtime.version", locale)}</dt>
              <dd>{runtime.version}</dd>
            </div>
            <div>
              <dt>{t("runtime.platform", locale)}</dt>
              <dd>{runtime.platform}</dd>
            </div>
          </dl>
        {/if}
      {/if}
    </main>
  </div>
</div>

<style>
  .shell {
    display: grid;
    grid-template-columns: 232px minmax(0, 1fr);
    min-height: 100vh;
    min-height: 100dvh;
  }

  .sidebar {
    display: flex;
    flex-direction: column;
    gap: var(--space-6);
    padding: var(--space-4);
    border-right: 1px solid var(--border);
    background: var(--card);
  }

  .brand {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-1) var(--space-2);
  }

  .brand-name {
    font-size: 16px;
    font-weight: 700;
    letter-spacing: 0.02em;
  }

  nav ul {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }

  .nav-item {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    width: 100%;
    min-height: 36px;
    padding: var(--space-2) var(--space-3);
    border: 1px solid transparent;
    border-left-width: 3px;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--muted-foreground);
    font-weight: 500;
    text-align: left;
    cursor: pointer;
  }

  .nav-item:hover {
    background: var(--background);
    color: var(--foreground);
  }

  .nav-item[aria-current="page"] {
    border-color: var(--border);
    border-left-color: var(--primary);
    background: var(--background);
    color: var(--foreground);
    font-weight: 600;
  }

  .nav-icon {
    flex-shrink: 0;
  }

  .content {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }

  .topbar {
    display: flex;
    justify-content: flex-end;
    padding: var(--space-3) var(--space-6);
    border-bottom: 1px solid var(--border);
  }

  main {
    flex: 1;
    padding: var(--space-6);
  }

  h1 {
    margin: 0 0 var(--space-2);
    font-size: 24px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }

  .description {
    margin: 0;
    max-width: 60ch;
    color: var(--muted-foreground);
  }

  .runtime {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(160px, 1fr));
    gap: var(--space-4);
    margin: var(--space-6) 0 0;
    padding: var(--space-4);
    border: 1px solid var(--border);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  .runtime dt {
    color: var(--muted-foreground);
    font-size: 12px;
  }

  .runtime dd {
    margin: var(--space-1) 0 0;
    font-weight: 600;
  }

  @media (max-width: 720px) {
    .shell {
      grid-template-columns: 1fr;
    }

    .sidebar {
      gap: var(--space-3);
      padding: var(--space-3);
      border-right: none;
      border-bottom: 1px solid var(--border);
    }

    nav ul {
      flex-direction: row;
      overflow-x: auto;
    }

    .nav-item {
      width: auto;
      white-space: nowrap;
    }

    .topbar {
      padding: var(--space-3) var(--space-4);
    }

    main {
      padding: var(--space-4);
    }
  }
</style>
