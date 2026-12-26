<script setup lang="ts">
import { computed, ref } from 'vue'
import { withBase } from 'vitepress'

type Address = { id: string; amount: number; gas: boolean; risky?: boolean }

// Example balances in whole USDC. Every fifth address holds no coin for its own fee.
const AMOUNTS = [36, 12, 80, 5, 24, 150, 9, 41, 18, 64, 7, 95, 30, 15, 52, 11, 120, 22, 46, 8, 73, 27, 14, 61]
const addresses: Address[] = AMOUNTS.map((amount, i) => ({
  id: (0x3fa1 + i * 2749).toString(16),
  amount,
  gas: i % 5 !== 0,
  risky: i === 11,
}))
const usable = addresses.filter((a) => !a.risky).sort((a, b) => b.amount - a.amount)
const total = usable.reduce((sum, a) => sum + a.amount, 0)
const amount = ref(320)

/** The Wallet's own rule: one address that covers it all, else the largest first. */
const sent = computed(() => {
  const covering = usable.filter((a) => a.amount >= amount.value)
  const single = covering.find((a) => a.gas) ?? covering[0]
  if (single) return new Map([[single.id, amount.value]])
  const parts = new Map<string, number>()
  let left = amount.value
  for (const a of usable) {
    if (!left) break
    const part = Math.min(a.amount, left)
    parts.set(a.id, part)
    left -= part
  }
  return parts
})
const helped = computed(() => usable.filter((a) => sent.value.has(a.id) && !a.gas).length)
const summary = computed(() => {
  const n = sent.value.size
  const transfers = `${n} ${n === 1 ? 'transfer' : 'transfers'}`
  if (!helped.value) return `${transfers}, ${n === 1 ? 'paying its' : 'each paying its'} own network fee.`
  if (n === 1) return `${transfers}. Another address pays its network fee.`
  return `${transfers}. Another address pays the network fee for ${helped.value} of them.`
})
function note(a: Address) {
  if (a.risky) return 'held back'
  const part = sent.value.get(a.id)
  if (part === undefined) return ''
  return part === a.amount ? 'sends all' : `sends ${part}`
}

const paths = [
  ['/getting-started', 'Install the Wallet', 'Download it, create an account and receive a first payment'],
  ['/send', 'Understand a send', 'Which addresses it uses, who pays the fees and what is held back'],
  ['/features', 'See what it can do', 'Portfolio, activity, projects, stores and collecting'],
  ['/architecture', 'Judge the security', 'The vault, the safety boundaries and what leaves your device'],
  ['/apple', 'Build it yourself', 'Xcode projects, signing, tests and releases'],
]
</script>

<template>
  <div class="home">
    <header class="home-hero">
      <h1>A thousand addresses. One balance.</h1>
      <p>
        When every order is paid to its own address, your money ends up everywhere. Payroof Wallet
        shows it as one balance and sends it as one payment. Your keys never leave your Mac or iPhone.
      </p>
      <div class="home-actions">
        <a class="home-button primary" href="https://github.com/payroof/wallet/releases/latest/download/Payroof.dmg">Download for macOS</a>
        <a class="home-button" :href="withBase('/getting-started')">Read the guide</a>
      </div>
    </header>

    <section class="home-demo" aria-labelledby="demo">
      <h2 id="demo">Send an amount</h2>
      <p>Move the slider. The addresses that light up are the ones the Wallet would draw on.</p>
      <div class="home-panel">
        <div class="ask">
          <label for="amount">You send</label>
          <output for="amount">{{ amount }} <small>of {{ total }} USDC</small></output>
          <input id="amount" v-model.number="amount" type="range" min="5" :max="total" step="5" :aria-valuetext="`${amount} USDC`">
          <p aria-live="polite">{{ summary }}</p>
        </div>
        <ul>
          <li v-for="a in addresses" :key="a.id" :class="{ lit: sent.has(a.id), risky: a.risky }">
            <code>0x{{ a.id }}…</code>
            <strong>{{ a.amount }}</strong>
            <small>{{ note(a) }}</small>
          </li>
        </ul>
      </div>
      <p class="legend">
        The dashed address was paid by a sender that screening flags. The Wallet keeps it out of a send
        unless you include it.
      </p>
    </section>

    <nav class="home-paths" aria-label="Documentation">
      <h2>Where to next</h2>
      <ul>
        <li v-for="[link, title, text] in paths" :key="link">
          <a :href="withBase(link)"><strong>{{ title }}</strong><span>{{ text }}</span></a>
        </li>
      </ul>
    </nav>
  </div>
</template>

<style scoped>
.ask { display: grid; grid-template-columns: auto 1fr; gap: 6px 16px; align-items: baseline; padding: 24px 24px 20px; }
.ask label { color: var(--vp-c-text-2); }
.ask output { font-size: 28px; font-weight: 680; letter-spacing: -0.02em; font-variant-numeric: tabular-nums; }
.ask small { font-size: 15px; font-weight: 400; letter-spacing: 0; color: var(--vp-c-text-2); }
.ask input { grid-column: 1 / -1; width: 100%; height: 32px; accent-color: var(--lamp); cursor: pointer; }
.ask p { grid-column: 1 / -1; min-height: 24px; color: var(--vp-c-text-2); }
.home-panel ul {
  display: grid;
  grid-template-columns: repeat(8, 1fr);
  gap: 8px;
  padding: 20px 24px 24px;
  border-top: 1px solid var(--vp-c-divider);
  background: var(--vp-c-bg-alt);
}
.home-panel li {
  display: grid;
  gap: 2px;
  min-width: 0;
  padding: 10px 10px 8px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 9px;
  background: var(--vp-c-bg);
  transition: background-color 0.15s, border-color 0.15s, box-shadow 0.15s;
}
.home-panel code { overflow: hidden; font: 11px var(--vp-font-family-mono); color: var(--vp-c-text-2); }
.home-panel strong { font-size: 18px; font-weight: 650; line-height: 1.3; font-variant-numeric: tabular-nums; }
.home-panel li small { min-height: 17px; font-size: 11.5px; line-height: 17px; }
.lit { border-color: transparent; color: #241700; background: var(--lamp); box-shadow: 0 0 14px color-mix(in srgb, var(--lamp) 45%, transparent); }
.home-panel .lit { border-color: transparent; background: var(--lamp); }
.home-panel .lit code { color: inherit; }
.home-panel .risky { border-style: dashed; border-color: var(--vp-c-text-3); background: none; color: var(--vp-c-text-2); }
.legend { margin-top: 12px; max-width: 75ch; font-size: 14px; color: var(--vp-c-text-2); }
@media (max-width: 959px) { .home-panel ul { grid-template-columns: repeat(6, 1fr); } }
@media (max-width: 639px) {
  .home-panel ul { grid-template-columns: repeat(4, 1fr); gap: 6px; padding: 14px; }
  .home-panel li { padding: 8px 7px 6px; }
  .home-panel code { font-size: 10px; }
  .ask { padding: 20px 18px 16px; }
}
</style>
