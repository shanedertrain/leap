// MathJax v3 configuration for MkDocs Material (Arithmatex generic mode)
window.MathJax = {
  tex: {
    inlineMath: [['$', '$'], ['\\(', '\\)']],
    displayMath: [['$$', '$$'], ['\\[', '\\]']],
    processEscapes: true,
    packages: {'[+]': ['ams', 'base']}
  },
  chtml: {
    scale: 1.05,
    matchFontHeight: false
  },
  options: {
    enableMenu: false,
    enableExplorer: false
  }
};

