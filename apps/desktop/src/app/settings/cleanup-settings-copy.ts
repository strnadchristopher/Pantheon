const en = {
  title: 'Disk cleanup',
  automatic: 'Automatic cleanup',
  description: 'Remove eligible agent-created files when Hermes is idle or disk space is low.',
  warn: 'Warn below (MiB)',
  act: 'Clean up below (MiB)',
  critical: 'Pause heavy work below (MiB)',
  thresholds: 'Free space thresholds',
  save: 'Save thresholds',
  run: 'Run now',
  last: 'Last run',
  never: 'No cleanup runs yet',
  loading: 'Loading cleanup settings…',
  freed: (bytes: string, errors: string) => `${bytes} bytes freed · ${errors} errors`
}

const copy: Record<string, typeof en> = {
  de: {
    title: 'Datenträgerbereinigung', automatic: 'Automatische Bereinigung',
    description: 'Berechtigte Agent-Dateien bei Inaktivität oder knappem Speicherplatz entfernen.',
    warn: 'Warnen unter (MiB)', act: 'Bereinigen unter (MiB)', critical: 'Aufwendige Arbeiten pausieren unter (MiB)',
    thresholds: 'Schwellenwerte für freien Speicherplatz', save: 'Schwellenwerte speichern', run: 'Jetzt ausführen',
    last: 'Letzter Lauf', never: 'Noch keine Bereinigung', loading: 'Bereinigungseinstellungen werden geladen…',
    freed: (bytes, errors) => `${bytes} Bytes freigegeben · ${errors} Fehler`
  },
  es: {
    title: 'Limpieza de disco', automatic: 'Limpieza automática',
    description: 'Elimina archivos aptos creados por el agente cuando Hermes está inactivo o queda poco espacio.',
    warn: 'Avisar por debajo de (MiB)', act: 'Limpiar por debajo de (MiB)', critical: 'Pausar tareas pesadas por debajo de (MiB)',
    thresholds: 'Umbrales de espacio libre', save: 'Guardar umbrales', run: 'Ejecutar ahora',
    last: 'Última ejecución', never: 'Todavía no se ha ejecutado', loading: 'Cargando ajustes de limpieza…',
    freed: (bytes, errors) => `${bytes} bytes liberados · ${errors} errores`
  },
  fr: {
    title: 'Nettoyage du disque', automatic: 'Nettoyage automatique',
    description: 'Supprime les fichiers admissibles créés par l’agent lorsque Hermes est inactif ou que l’espace manque.',
    warn: 'Avertir sous (Mio)', act: 'Nettoyer sous (Mio)', critical: 'Suspendre les tâches lourdes sous (Mio)',
    thresholds: 'Seuils d’espace libre', save: 'Enregistrer les seuils', run: 'Exécuter maintenant',
    last: 'Dernière exécution', never: 'Aucun nettoyage effectué', loading: 'Chargement des paramètres de nettoyage…',
    freed: (bytes, errors) => `${bytes} octets libérés · ${errors} erreurs`
  },
  ja: {
    title: 'ディスクのクリーンアップ', automatic: '自動クリーンアップ',
    description: 'Hermes がアイドル状態またはディスク容量不足のとき、エージェントが作成した対象ファイルを削除します。',
    warn: '警告するしきい値（MiB）', act: 'クリーンアップするしきい値（MiB）', critical: '負荷の高い作業を一時停止するしきい値（MiB）',
    thresholds: '空き容量のしきい値', save: 'しきい値を保存', run: '今すぐ実行',
    last: '前回の実行', never: '実行履歴はありません', loading: 'クリーンアップ設定を読み込み中…',
    freed: (bytes, errors) => `${bytes} バイト解放 · エラー ${errors} 件`
  },
  ru: {
    title: 'Очистка диска', automatic: 'Автоматическая очистка',
    description: 'Удаляет подходящие файлы агента, когда Hermes простаивает или мало места на диске.',
    warn: 'Предупреждать ниже (МиБ)', act: 'Очищать ниже (МиБ)', critical: 'Приостанавливать тяжёлые задачи ниже (МиБ)',
    thresholds: 'Пороги свободного места', save: 'Сохранить пороги', run: 'Запустить сейчас',
    last: 'Последний запуск', never: 'Очистка ещё не запускалась', loading: 'Загрузка настроек очистки…',
    freed: (bytes, errors) => `Освобождено байт: ${bytes} · Ошибок: ${errors}`
  },
  zh: {
    title: '磁盘清理', automatic: '自动清理',
    description: '当 Hermes 空闲或磁盘空间不足时，删除符合条件的代理生成文件。',
    warn: '低于此值时警告（MiB）', act: '低于此值时清理（MiB）', critical: '低于此值时暂停高负载任务（MiB）',
    thresholds: '可用空间阈值', save: '保存阈值', run: '立即运行',
    last: '上次运行', never: '尚未运行清理', loading: '正在加载清理设置…',
    freed: (bytes, errors) => `已释放 ${bytes} 字节 · ${errors} 个错误`
  },
  'zh-hant': {
    title: '磁碟清理', automatic: '自動清理',
    description: '當 Hermes 閒置或磁碟空間不足時，刪除符合條件的代理程式產生檔案。',
    warn: '低於此值時警告（MiB）', act: '低於此值時清理（MiB）', critical: '低於此值時暫停高負載工作（MiB）',
    thresholds: '可用空間門檻', save: '儲存門檻', run: '立即執行',
    last: '上次執行', never: '尚未執行清理', loading: '正在載入清理設定…',
    freed: (bytes, errors) => `已釋放 ${bytes} 位元組 · ${errors} 個錯誤`
  },
  ar: {
    title: 'تنظيف القرص', automatic: 'التنظيف التلقائي',
    description: 'يحذف ملفات الوكيل المؤهلة عندما يكون Hermes خاملًا أو تنخفض مساحة القرص.',
    warn: 'التحذير دون (MiB)', act: 'التنظيف دون (MiB)', critical: 'إيقاف المهام الثقيلة مؤقتًا دون (MiB)',
    thresholds: 'حدود المساحة الحرة', save: 'حفظ الحدود', run: 'تشغيل الآن',
    last: 'آخر تشغيل', never: 'لم تُشغّل عملية التنظيف بعد', loading: 'جارٍ تحميل إعدادات التنظيف…',
    freed: (bytes, errors) => `تم تحرير ${bytes} بايت · ${errors} أخطاء`
  }
}

export function cleanupSettingsCopy(locale: string): typeof en {
  const language = locale.split('-')[0]

  if (Object.hasOwn(copy, locale)) {return copy[locale]}

  return Object.hasOwn(copy, language) ? copy[language] : en
}
