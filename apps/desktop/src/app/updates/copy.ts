import { useI18n } from '@/i18n'

const labels = {
  en: ['Updates', 'Upstream briefing', 'Take now', 'Consider', 'Conflicts', 'Cherry-pick conflict',
    'Take', 'Skip', 'Ask', 'Reason for skipping', 'Cancel', 'No upstream changes to review.',
    'Could not read the upstream briefing.', 'Taken', 'Adapted', 'Skipped', 'Loading briefing', 'Show more'],
  de: ['Updates', 'Upstream-Übersicht', 'Jetzt übernehmen', 'Prüfen', 'Konflikte', 'Cherry-Pick-Konflikt',
    'Übernehmen', 'Überspringen', 'Fragen', 'Grund für das Überspringen', 'Abbrechen', 'Keine Upstream-Änderungen zur Prüfung.',
    'Die Upstream-Übersicht konnte nicht geladen werden.', 'Übernommen', 'Angepasst', 'Übersprungen', 'Übersicht wird geladen', 'Mehr anzeigen'],
  es: ['Actualizaciones', 'Resumen de cambios upstream', 'Incorporar ahora', 'Revisar', 'Conflictos', 'Conflicto de cherry-pick',
    'Incorporar', 'Omitir', 'Preguntar', 'Motivo para omitir', 'Cancelar', 'No hay cambios upstream que revisar.',
    'No se pudo cargar el resumen.', 'Incorporado', 'Adaptado', 'Omitido', 'Cargando resumen', 'Mostrar más'],
  fr: ['Mises à jour', 'Bilan des changements amont', 'Intégrer maintenant', 'Examiner', 'Conflits', 'Conflit de cherry-pick',
    'Intégrer', 'Ignorer', 'Demander', 'Motif du refus', 'Annuler', 'Aucun changement amont à examiner.',
    'Impossible de charger le bilan.', 'Intégré', 'Adapté', 'Ignoré', 'Chargement du bilan', 'Voir plus'],
  ja: ['アップデート', 'アップストリーム概要', '今すぐ取り込む', '検討', '競合', 'チェリーピックの競合',
    '取り込む', 'スキップ', '質問', 'スキップする理由', 'キャンセル', '確認する変更はありません。',
    '概要を読み込めませんでした。', '取り込み済み', '適応済み', 'スキップ済み', '概要を読み込み中', 'もっと表示'],
  ru: ['Обновления', 'Сводка вышестоящего проекта', 'Принять сейчас', 'Рассмотреть', 'Конфликты', 'Конфликт cherry-pick',
    'Принять', 'Пропустить', 'Спросить', 'Причина пропуска', 'Отмена', 'Изменений для проверки нет.',
    'Не удалось загрузить сводку.', 'Принято', 'Адаптировано', 'Пропущено', 'Загрузка сводки', 'Показать ещё'],
  zh: ['更新', '上游更新简报', '立即采纳', '待评估', '冲突', 'Cherry-pick 冲突',
    '采纳', '跳过', '询问', '跳过原因', '取消', '没有待审查的上游更改。',
    '无法读取上游更新简报。', '已采纳', '已适配', '已跳过', '正在加载简报', '显示更多'],
  'zh-Hant': ['更新', '上游更新簡報', '立即採納', '待評估', '衝突', 'Cherry-pick 衝突',
    '採納', '略過', '詢問', '略過原因', '取消', '沒有待審查的上游變更。',
    '無法讀取上游更新簡報。', '已採納', '已調整', '已略過', '正在載入簡報', '顯示更多'],
  ar: ['التحديثات', 'موجز تغييرات المصدر', 'دمج الآن', 'للمراجعة', 'تعارضات', 'تعارض في الانتقاء',
    'دمج', 'تخطي', 'اسأل', 'سبب التخطي', 'إلغاء', 'لا توجد تغييرات للمراجعة.',
    'تعذّرت قراءة الموجز.', 'دُمج', 'كُيّف', 'تم التخطي', 'جارٍ تحميل الموجز', 'عرض المزيد']
} satisfies Record<string, readonly string[]>

export function useUpdatesCopy() {
  const { locale } = useI18n()

  const [title, heading, recommended, consider, conflicts, conflict, take, skip, ask, reason, cancel, empty,
    unavailable, taken, adapted, skipped, loading, more] = labels[locale as keyof typeof labels] ?? labels.en

  return { title, heading, recommended, consider, conflicts, conflict, take, skip, ask, reason, cancel, empty,
    unavailable, taken, adapted, skipped, loading, more }
}
