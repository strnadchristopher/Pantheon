---
sidebar_position: 1
title: "Nous Research API"
description: "通过显式设置 Nous API 密钥运行推理。"
---

# Nous Research API


在 `pantheon model` 中选择 **Nous Research API**，并输入 `NOUS_API_KEY`。密钥保存在当前配置档案的 `.env` 中，推理请求发送到 Nous 公共 API。可以在对话中使用 `/model` 切换已配置的模型。

如果现有配置仍指向已停用的 Nous 欢迎或 Portal 端点，请重新运行 `pantheon model` 以选择公共 API 或其他服务商。已有的身份验证文件保留在磁盘上。

参见[服务商配置](./providers.md)。
