/** @type {import('tailwindcss').Config} */
export default {
  content: ['./index.html', './src/**/*.{js,ts,jsx,tsx}'],
  darkMode: 'class',
  theme: {
    extend: {
      // 颜色 - 使用 CSS 变量，支持主题切换
      colors: {
        accent: 'var(--color-accent)',
        'accent-hover': 'var(--color-accent-hover)',
        'bg-main': 'var(--color-bg-main)',
        'bg-sidebar': 'var(--color-bg-sidebar)',
        'bg-canvas': 'var(--color-bg-canvas)',
        'text-primary': 'var(--color-text-primary)',
        'text-secondary': 'var(--color-text-secondary)',
        'glass-bg': 'var(--glass-bg)',
        'glass-border': 'var(--glass-border)',
        success: 'var(--color-success)',
        danger: 'var(--color-danger)',
        skill: 'var(--color-skill)',
      },

      borderRadius: {
        sm: '6px',
        md: '8px',
        lg: '10px',
        xl: '12px',
        '2xl': '14px',
        '3xl': '16px',
        composer: '12px',
      },

      // 宽度
      width: {
        sidebar: '280px',
        inspector: '360px',
      },

      // 最小/最大宽度
      minWidth: {
        sidebar: '248px',
        inspector: '280px',
      },
      maxWidth: {
        sidebar: '420px',
        inspector: '760px',
      },

      boxShadow: {
        'card-soft': '0 2px 8px rgba(0, 0, 0, 0.04)',
        'card-strong': '0 4px 16px rgba(0, 0, 0, 0.08)',
        panel: '0 2px 10px rgba(0, 0, 0, 0.05)',
        shell: '0 4px 14px rgba(31, 31, 29, 0.08)',
        composer: '0 6px 20px rgba(0, 0, 0, 0.12)',
        dropdown: '0 12px 32px rgba(0, 0, 0, 0.18)',
        'dark-card': '0 2px 8px rgba(0, 0, 0, 0.30)',
        'dark-panel': '0 4px 16px rgba(0, 0, 0, 0.35)',
        glow: '0 0 24px rgba(125, 211, 199, 0.24)',
        glass: '0 18px 52px rgba(0, 0, 0, 0.14)',
      },

      // 字体 - 匹配 Kun 设计
      fontFamily: {
        sans: ['var(--font-ui)'],
        display: ['var(--font-ui)'],
        mono: ['var(--font-mono)'],
      },

      // 动画时长 - 匹配 Kun 设计
      transitionDuration: {
        micro: '140ms',
        standard: '150ms',
        deep: '300ms',
      },

      // 动画
      animation: {
        'pulse-soft': 'pulse-soft 2.4s ease-in-out infinite',
        shimmer: 'shimmer 1.8s ease-in-out infinite',
      },

      keyframes: {
        'pulse-soft': {
          '0%, 100%': { opacity: '1' },
          '50%': { opacity: '0.7' },
        },
        shimmer: {
          '0%': { backgroundPosition: '-200% 0' },
          '100%': { backgroundPosition: '200% 0' },
        },
      },
    },
  },
  plugins: [],
};
