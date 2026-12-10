<script lang="ts">
  import qrcode from "qrcode-generator";

  let { value, label, size = 192 }: { value: string; label: string; size?: number } = $props();

  // Drawn locally from the text; nothing is fetched or sent anywhere.
  let path = $derived.by(() => {
    const code = qrcode(0, "M");
    code.addData(value, "Byte");
    code.make();
    const count = code.getModuleCount();
    let d = "";
    for (let row = 0; row < count; row += 1) {
      for (let col = 0; col < count; col += 1) {
        if (code.isDark(row, col)) d += `M${col + 4} ${row + 4}h1v1h-1z`;
      }
    }
    return { d, total: count + 8 };
  });
</script>

<svg
  class="qr"
  role="img"
  aria-label={label}
  width={size}
  height={size}
  viewBox={`0 0 ${path.total} ${path.total}`}
  shape-rendering="crispEdges"
>
  <rect width={path.total} height={path.total} fill="#FFFFFF" />
  <path d={path.d} fill="#000000" />
</svg>

<style>
  .qr {
    display: block;
    border-radius: var(--radius-sm);
  }
</style>
