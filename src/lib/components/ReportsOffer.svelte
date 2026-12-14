<script lang="ts">
  // The one-time offer to send error reports (D39): shown a little after
  // launch to anyone who hasn't answered yet (a new install, or the first
  // launch after updating to a version that has it). Either answer, or the
  // switch in Settings, means it isn't shown again; closing Encore without
  // answering asks again next time.
  import { onMount } from "svelte";
  import { setErrorReports, ui } from "$lib/state.svelte";

  let due = $state(false);
  onMount(() => {
    const t = setTimeout(() => (due = true), 8000);
    return () => clearTimeout(t);
  });
</script>

{#if due && ui.errorReports.available && !ui.errorReports.asked}
  <div class="offer" role="dialog" aria-labelledby="offer-title" aria-describedby="offer-text">
    <b id="offer-title">Send error reports?</b>
    <p id="offer-text">
      When a song won't play because YouTube changed something, a report helps fix Encore sooner. It holds the error, the Encore version and your system, never your account, what you play or search for.
      You can change this in Settings → Playback.
    </p>
    <div class="btns">
      <button class="pill" onclick={() => void setErrorReports(false)}>Not now</button>
      <button class="pill primary" onclick={() => void setErrorReports(true).then(() => ui.say("Error reports are on"))}>Send reports</button>
    </div>
  </div>
{/if}

<style>
  .offer {
    position: fixed;
    right: 16px;
    bottom: calc(var(--deck-h) + 16px);
    z-index: 57;
    width: min(380px, calc(100vw - 32px));
    padding: 16px 18px;
    border-radius: 16px;
    background: var(--raise);
    border: 1px solid var(--line);
    box-shadow: var(--shadow);
    animation: pop 0.2s var(--ease);
  }
  b {
    font-weight: 650;
    font-size: 14.5px;
  }
  p {
    margin: 6px 0 0;
    font-size: 13px;
    line-height: 1.45;
    color: var(--mute);
  }
  .btns {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  @keyframes pop {
    from {
      opacity: 0;
      transform: translateY(6px);
    }
  }
</style>
