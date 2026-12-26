import { defineConfig } from 'vitepress'
import { extendMarkdown } from './markdown'

const repository = 'https://github.com/payroof/wallet'
const site = 'https://payroof.github.io/wallet/'

export default defineConfig({
  title: 'Payroof Wallet',
  description: 'A self-custody EVM wallet for macOS and iOS that receives on millions of addresses and sends from all of them as one balance.',
  lang: 'en',
  base: '/wallet/',
  cleanUrls: true,
  lastUpdated: true,
  sitemap: { hostname: site },
  head: [
    ['link', { rel: 'icon', href: '/wallet/icon.png' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:site_name', content: 'Payroof Wallet' }],
  ],
  transformPageData(page) {
    const path = page.relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '')
    page.frontmatter.head ??= []
    page.frontmatter.head.push(
      ['link', { rel: 'canonical', href: site + path }],
      ['meta', { property: 'og:title', content: page.title }],
      ['meta', { property: 'og:description', content: page.description }],
    )
  },
  markdown: { config: extendMarkdown(repository) },
  themeConfig: {
    logo: '/icon.png',
    outline: [2, 3],
    search: { provider: 'local' },
    nav: [
      { text: 'Guide', link: '/getting-started', activeMatch: '/(getting-started|features|send)' },
      { text: 'Architecture', link: '/architecture' },
      {
        text: 'Projects',
        items: [
          { text: 'Payroof', link: 'https://payroof.github.io/payroof/' },
          { text: 'Stor', link: 'https://payroof.github.io/stor/' },
          { text: 'Roofer', link: 'https://payroof.github.io/roofer/' },
        ],
      },
    ],
    sidebar: [
      {
        text: 'Use the Wallet',
        items: [
          { text: 'Getting started', link: '/getting-started' },
          { text: 'Features', link: '/features' },
          { text: 'Sending and screening', link: '/send' },
        ],
      },
      {
        text: 'Under the hood',
        items: [
          { text: 'Architecture', link: '/architecture' },
          { text: 'Payroof client', link: '/api-client' },
        ],
      },
      {
        text: 'Contribute',
        items: [
          { text: 'Apple apps', link: '/apple' },
          { text: 'Changelog', link: '/changelog' },
        ],
      },
    ],
    socialLinks: [{ icon: 'github', link: repository }],
    editLink: { pattern: `${repository}/edit/main/docs/:path`, text: 'Edit this page' },
  },
})
