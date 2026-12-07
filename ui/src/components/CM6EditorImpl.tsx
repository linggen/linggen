import React, { useMemo, useState, useEffect, useSyncExternalStore } from 'react';
import CodeMirror from '@uiw/react-codemirror';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { languages } from '@codemirror/language-data';
import { LanguageDescription } from '@codemirror/language';
import { oneDark } from '@codemirror/theme-one-dark';
import { EditorView } from '@codemirror/view';
import type { Extension } from '@codemirror/state';
import {
  livePreviewPlugin,
  livePreviewTableField,
  livePreviewTheme,
  livePreviewLightTheme,
} from './cm6-live-preview';

export interface CM6EditorProps {
  value: string;
  onChange: (value: string) => void;
  readOnly?: boolean;
  livePreview?: boolean;
  /** File path used for syntax detection. Falls back to markdown when absent. */
  filePath?: string;
}

const DARK = '(prefers-color-scheme: dark)';
const prefersDark = () => !!window.matchMedia?.(DARK).matches;
const subscribeDark = (onChange: () => void) => {
  const query = window.matchMedia?.(DARK);
  query?.addEventListener('change', onChange);
  return () => query?.removeEventListener('change', onChange);
};

export const CM6EditorImpl: React.FC<CM6EditorProps> = ({ value, onChange, readOnly = false, livePreview = false, filePath }) => {
  // The page is dark by the system's setting (index.css's prefers-color-scheme),
  // never by a class; the editor follows it, and follows a switch while open.
  const isDark = useSyncExternalStore(subscribeDark, prefersDark, () => false);

  // Resolve language extension from filePath via @codemirror/language-data
  const [langExt, setLangExt] = useState<Extension | null>(null);
  const isMarkdownFile = !filePath || /\.md$/i.test(filePath);

  useEffect(() => {
    if (!filePath || isMarkdownFile) {
      setLangExt(null);
      return;
    }
    const desc = LanguageDescription.matchFilename(languages, filePath);
    if (!desc) {
      setLangExt(null);
      return;
    }
    // A syntax that loads after another file was opened is not this file's.
    let live = true;
    desc.load().then((support) => { if (live) setLangExt(support); });
    return () => { live = false; };
  }, [filePath, isMarkdownFile]);

  const extensions = useMemo(() => {
    const exts: Extension[] = [];
    if (isMarkdownFile) {
      exts.push(
        markdown({
          base: markdownLanguage,
          codeLanguages: languages,
        }),
      );
    } else if (langExt) {
      exts.push(langExt);
    }
    exts.push(EditorView.lineWrapping);
    if (livePreview && isMarkdownFile) {
      exts.push(livePreviewPlugin);
      // Block-decoration field for tables (must come from a StateField,
      // not the plugin above).
      exts.push(livePreviewTableField);
      exts.push(livePreviewTheme);
      if (!isDark) {
        exts.push(livePreviewLightTheme);
      }
    }
    return exts;
  }, [livePreview, isDark, isMarkdownFile, langExt]);

  return (
    <CodeMirror
      value={value}
      onChange={onChange}
      readOnly={readOnly}
      height="auto"
      theme={isDark ? oneDark : 'light'}
      extensions={extensions}
      basicSetup={{
        lineNumbers: !livePreview,
        foldGutter: true,
        highlightActiveLineGutter: !livePreview,
        highlightActiveLine: true,
        history: true,
      }}
    />
  );
};
