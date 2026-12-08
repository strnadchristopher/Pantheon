const en = {
  label: 'Talk like me',
  description: 'Learn from messages you type. Changes to reply style apply to new chats.',
  empty: 'The profile appears here after Hermes has enough examples.',
  unavailable: 'Could not load the writing style settings.',
  saveFailed: 'Could not save Talk like me.'
}

export const writingStyleCopy: Record<string, typeof en> = {
  en,
  de: {
    label: 'Schreib wie ich',
    description: 'Lernt aus deinen getippten Nachrichten. Stiländerungen gelten für neue Chats.',
    empty: 'Das Profil erscheint hier, sobald Hermes genug Beispiele hat.',
    unavailable: 'Die Schreibstil-Einstellungen konnten nicht geladen werden.',
    saveFailed: 'Die Schreibstil-Einstellung konnte nicht gespeichert werden.'
  },
  es: {
    label: 'Habla como yo',
    description: 'Aprende de los mensajes que escribes. Los cambios de estilo se aplican a los chats nuevos.',
    empty: 'El perfil aparecerá aquí cuando Hermes tenga suficientes ejemplos.',
    unavailable: 'No se pudieron cargar los ajustes de estilo de escritura.',
    saveFailed: 'No se pudo guardar la preferencia de estilo.'
  },
  fr: {
    label: 'Parle comme moi',
    description: 'Apprend de vos messages saisis. Le style des réponses change dans les nouvelles discussions.',
    empty: 'Le profil apparaîtra ici quand Hermes aura assez d’exemples.',
    unavailable: 'Impossible de charger les réglages du style rédactionnel.',
    saveFailed: 'Impossible d’enregistrer la préférence de style.'
  },
  ja: {
    label: '私の話し方に合わせる',
    description: '入力したメッセージから学びます。文体の変更は新しいチャットに適用されます。',
    empty: '十分な例が集まると、ここにプロファイルが表示されます。',
    unavailable: '文体設定を読み込めませんでした。',
    saveFailed: '文体設定を保存できませんでした。'
  },
  ru: {
    label: 'Говори как я',
    description: 'Учится на сообщениях, которые вы набираете. Изменения стиля действуют в новых чатах.',
    empty: 'Профиль появится здесь, когда у Hermes будет достаточно примеров.',
    unavailable: 'Не удалось загрузить настройки стиля письма.',
    saveFailed: 'Не удалось сохранить настройку стиля.'
  },
  zh: {
    label: '像我一样说话',
    description: '从你键入的消息中学习。回复风格的更改会应用于新聊天。',
    empty: 'Hermes 收集到足够示例后，风格档案会显示在这里。',
    unavailable: '无法加载写作风格设置。',
    saveFailed: '无法保存写作风格设置。'
  },
  'zh-Hant': {
    label: '像我一樣說話',
    description: '從你鍵入的訊息中學習。回覆風格的變更會套用到新聊天。',
    empty: 'Hermes 收集到足夠範例後，風格檔案會顯示在這裡。',
    unavailable: '無法載入寫作風格設定。',
    saveFailed: '無法儲存寫作風格設定。'
  },
  ar: {
    label: 'تحدث مثلي',
    description: 'يتعلم من الرسائل التي تكتبها. تُطبّق تغييرات أسلوب الرد في المحادثات الجديدة.',
    empty: 'سيظهر الملف هنا بعد أن يجمع Hermes أمثلة كافية.',
    unavailable: 'تعذّر تحميل إعدادات أسلوب الكتابة.',
    saveFailed: 'تعذّر حفظ إعداد أسلوب الكتابة.'
  }
}

export const defaultWritingStyleCopy = en
