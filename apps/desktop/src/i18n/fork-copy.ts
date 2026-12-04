import type { BundledLocale, Locale } from './types'

interface ForkCopy {
  available: string
  downloading: string
  restart: string
  waiting: string
  error: string
  retry: string
  draft: string
}

const copy: Record<BundledLocale, ForkCopy> = {
  en: {
    available: 'Update available',
    downloading: 'Downloading… {percent}%',
    restart: 'Restart to finish updating',
    waiting: 'Restarting after current reply…',
    error: 'Update failed.',
    retry: 'Retry',
    draft: 'Draft'
  },
  de: {
    available: 'Update verfügbar',
    downloading: 'Wird heruntergeladen… {percent}%',
    restart: 'Zum Abschluss neu starten',
    waiting: 'Neustart nach der aktuellen Antwort…',
    error: 'Update fehlgeschlagen.',
    retry: 'Erneut versuchen',
    draft: 'Entwurf'
  },
  es: {
    available: 'Actualización disponible',
    downloading: 'Descargando… {percent}%',
    restart: 'Reiniciar para terminar de actualizar',
    waiting: 'Reinicio después de la respuesta actual…',
    error: 'Error al actualizar.',
    retry: 'Reintentar',
    draft: 'Borrador'
  },
  fr: {
    available: 'Mise à jour disponible',
    downloading: 'Téléchargement… {percent} %',
    restart: 'Redémarrer pour terminer la mise à jour',
    waiting: 'Redémarrage après la réponse en cours…',
    error: 'Échec de la mise à jour.',
    retry: 'Réessayer',
    draft: 'Brouillon'
  },
  ja: {
    available: 'アップデートがあります',
    downloading: 'ダウンロード中… {percent}%',
    restart: '再起動してアップデートを完了',
    waiting: '現在の応答が終わり次第、再起動します…',
    error: 'アップデートに失敗しました。',
    retry: '再試行',
    draft: '下書き'
  },
  ar: {
    available: 'يتوفر تحديث',
    downloading: 'جارٍ التنزيل… {percent}٪',
    restart: 'أعد التشغيل لإكمال التحديث',
    waiting: 'ستتم إعادة التشغيل بعد الرد الحالي…',
    error: 'تعذّر التحديث.',
    retry: 'إعادة المحاولة',
    draft: 'مسودة'
  },
  ru: {
    available: 'Доступно обновление',
    downloading: 'Загрузка… {percent}%',
    restart: 'Перезапустить для завершения обновления',
    waiting: 'Перезапуск после текущего ответа…',
    error: 'Не удалось обновить.',
    retry: 'Повторить',
    draft: 'Черновик'
  },
  zh: {
    available: '有可用更新',
    downloading: '正在下载… {percent}%',
    restart: '重启以完成更新',
    waiting: '当前回复结束后将重启…',
    error: '更新失败。',
    retry: '重试',
    draft: '草稿'
  },
  'zh-hant': {
    available: '有可用更新',
    downloading: '正在下載… {percent}%',
    restart: '重新啟動以完成更新',
    waiting: '目前的回覆結束後將重新啟動…',
    error: '更新失敗。',
    retry: '重試',
    draft: '草稿'
  }
}

export function forkCopy(locale: Locale): ForkCopy {
  return copy[locale as BundledLocale] ?? copy[locale.split('-')[0] as BundledLocale] ?? copy.en
}
