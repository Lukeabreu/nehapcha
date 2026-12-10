<script lang="ts">
  let { size = 32, title }: { size?: number; title?: string } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 32 32"
  fill="none"
  xmlns="http://www.w3.org/2000/svg"
  role={title ? "img" : undefined}
  aria-hidden={title ? undefined : "true"}
  focusable="false"
>
  {#if title}<title>{title}</title>{/if}
  <rect width="32" height="32" rx="7" fill="#171B22" />
  <rect x="0.75" y="0.75" width="30.5" height="30.5" rx="6.25" stroke="#303947" stroke-width="1.5" />
  <path
    d="M9 23V9l14 14V9"
    stroke="#7C3AED"
    stroke-width="3"
    stroke-linecap="round"
    stroke-linejoin="round"
  />
  <rect x="13" y="13" width="6" height="6" rx="1" fill="#67E8F9" />
</svg>
