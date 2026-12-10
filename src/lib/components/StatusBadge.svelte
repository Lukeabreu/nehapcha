<script lang="ts">
  let {
    label,
    value,
    tone = "neutral"
  }: {
    label: string;
    value?: string;
    tone?: "neutral" | "active" | "danger";
  } = $props();
</script>

<span class="badge" data-tone={tone}>
  <span class="dot" aria-hidden="true"></span>
  <span class="label">{label}</span>
  {#if value}<span class="value">{value}</span>{/if}
</span>

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--target-min);
    padding: var(--space-1) var(--space-3);
    border: 1px solid var(--border);
    border-radius: 999px;
    background: var(--card);
    color: var(--muted-foreground);
    font-size: 12px;
    line-height: 1.4;
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--muted-foreground);
  }

  .badge[data-tone="active"] .dot {
    background: var(--focus);
  }

  .badge[data-tone="danger"] .dot {
    background: var(--danger);
  }

  .value {
    color: var(--foreground);
    font-weight: 600;
  }
</style>
