<!-- translated-from: README.md @ 1b81a1a66192 -->
<div align="center">

<img src="../media/logo.png" alt="Poem" width="88" />

# Poem

**你手機上的 AI 助理：說一句話，它替你操作 App、上網，把事情辦好。**

它在一塊看不見的背景螢幕上做事，你照樣滑你的手機。


<a href="../../LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-lightgrey" alt="license" /></a>

<br/>


<br/>

[English](../../README.md) · [简体中文](README.zh-CN.md) · 繁體中文 · [日本語](README.ja.md) · [한국어](README.ko.md) · [Español](README.es.md)

<sub>這份繁體中文版譯自簡體中文版。用詞不夠道地、或內容跟原文對不上的地方，歡迎直接發 PR 修改。</sub>

<br/>

<img src="../media/wechat-send-side.gif" alt="一句話，Poem 在背景螢幕上打開微信、找到聯絡人、送出訊息" width="640" />

<sub>一句話「給文件傳輸助手發一則訊息」：左邊是 Poem 的對話，右邊是它在背景螢幕上的每一步（4 倍速播放，聊天列表已打碼）</sub>

</div>

## 一句話，辦好一件事

<table>
<tr>
<td align="center" width="33%"><img src="../media/wechat-group.gif" width="230" alt="翻完微信群組，總結今天聊了什麼" /><br/><b>「總結一下群組裡今天聊了什麼」</b><br/><sub>在背景翻完聊天紀錄再總結</sub></td>
<td align="center" width="33%"><img src="../media/amazon-cart.gif" width="230" alt="在購物網站挑充電器加入購物車" /><br/><b>「30 美元以內、4.5 星以上的充電器」</b><br/><sub>挑好加入購物車，停在結帳前</sub></td>
<td align="center" width="33%"><img src="../media/xhs-summary.gif" width="230" alt="總結一位創作者最近發的內容" /><br/><b>「總結這位創作者最近發了什麼」</b><br/><sub>打開 App 逐篇看完再整理</sub></td>
</tr>
</table>

<details>
<summary>更多示範</summary>

<table>
<tr>
<td align="center" width="33%"><img src="../media/boss-greet.gif" width="230" alt="在求職網站上向 3 個職缺打招呼" /><br/>在求職網站上向 3 個職缺打招呼</td>
<td align="center" width="33%"><img src="../media/google-flights.gif" width="230" alt="找最便宜的直飛航班" /><br/>找舊金山飛紐約最便宜的直飛</td>
<td align="center" width="33%"><img src="../media/hacker-news.gif" width="230" alt="念出首頁前 5 則和分數" /><br/>念出新聞網站首頁前 5 則</td>
</tr>
<tr>
<td align="center"><img src="../media/job-greet.jpg" width="230" alt="找職缺、打招呼" /><br/>找職缺、打招呼</td>
<td align="center"><img src="../media/music-vip.jpg" width="230" alt="看廣告領聽歌權益" /><br/>看廣告領聽歌權益</td>
<td align="center"><img src="../media/food-order.jpg" width="230" alt="湊滿額折扣點外送，付款前問你" /><br/>湊滿額折扣點外送，付款前問你</td>
</tr>
</table>

</details>

## 為什麼選 Poem

| | |
|---|---|
| 📱 **不佔用你的螢幕** | 在一塊獨立的背景螢幕上打開 App、點按、打字、翻頁，你照常用手機；想看就點開小畫面 |
| 🧩 **什麼 App 都能用** | 像人一樣看畫面、找按鈕，不需要 App 開放介面，也不用事先適配 |
| 🌐 **在網頁上直接叫它** | 在內建瀏覽器裡，對著正在看的這一頁說一句，它就在這一頁上做事；你一碰頁面它就停 |
| 🧠 **越用越上手** | 記得你說過的偏好；辦成的事會自動整理成技能，下次更快更穩 |
| 🔒 **按需共享資料** | 模型服務商與 Happy Relay 分別設定；只啟用需要的遠端與同步功能 |
| 🆓 **開源、免費** | Apache-2.0，程式碼全部公開 |

## 三步開始

1. **下載安裝**：使用本機建置或提供的 Poem APK，見[本機分發說明](../source-distribution.md)；套件名稱為 `jensen.poem`。
2. **使用既有設定**：透過現有 Happy 帳號入口登入，使用同步或匯入的設定；需要時再到設定新增服務商，啟動時不必重填 API（[模型與登入](../models.md)）。
3. **要操作手機 App 時**：照著設定裡「設定手機操作」的引導，在手機上配對一次無線偵錯（[設定指南](../setup-guide.md)）。只聊天、上網、處理檔案的話可以跳過這一步。

然後說一句試試：「幫我設明天早上 9:40 和 10:00 的鬧鐘」「每天早上 8 點看看天氣，會下雨才告訴我」。

> 💡 手邊有電腦？把這句話傳給電腦上的 AI 助手，它會幫你裝好：<br/>
> 請依本機 `docs/install-with-agent.md` 的步驟，將 Poem 安裝到透過 USB 連接的 Android 手機。

## 能做什麼

| | |
|---|---|
| **操作 App** | 讀長列表和聊天紀錄、點按輸入、分享文字到 App；登入、驗證碼、付款交給你接手 |
| **上網** | 內建電腦版瀏覽器，保留登入狀態，能讀頁面、下載上傳；翻頁有節奏，遇到攔截交給你 |
| **此刻的螢幕** | 點兩下懸浮膠囊，把你正在看的這個畫面傳給 Poem：「這要怎麼回」「幫我記下來」 |
| **定時與條件** | 「明早 9 點提醒我」「每週五做某件事」，時間到了在原本的對話裡執行 |
| **隨時插話、隨時停** | 任務進行中可以繼續補充要求，還沒處理的可以長按撤回或修改；停下後會交代做到哪裡，說「繼續」就接著做 |
| **按住說話** | 輸入框按住說話，字填進框裡改好再送出；懸浮膠囊長按說話，放開直接送出。用手機內建的語音辨識，沒有時可選服務商的語音模型 |
| **檔案與運算** | 每個對話一個 Linux 沙箱，跑 Python、Node 和 shell，處理你傳來的檔案（arm64） |
| **電腦上也能用** | 電腦上的 AI 工具透過 CLI + Skill 或 MCP 把任務交給 Poem（[從電腦使用 Poem](../computer.md)） |

預設是**詢問模式**：只有花錢（下單、付款）會先問你，其他事直接做完；也可以改成**自主模式**。詳見[詢問與自主](../modes.md)。

每一項怎麼用、有哪些細節，見[詳細說明](../features.md)。

<details>
<summary>已經寫好使用知識的 App 和網站（沒寫到的照樣能用）</summary>

完整清單見簡體中文版 README 的[「能做什么」](README.zh-CN.md#能做什么)一節，會隨內建知識自動更新。

</details>

<details>
<summary>支援的模型服務商</summary>

內建的服務商預設和「自定義」能接的介面類型，完整清單見簡體中文版 README 的[「能做什么」](README.zh-CN.md#能做什么)一節，會隨程式碼自動更新。

也可以不填 Key：用 ChatGPT（Plus / Pro）、xAI / Grok、OpenRouter 帳號登入。新增模型的步驟和各家登入的注意事項見[模型與登入](../models.md)。

</details>

## 能在哪些手機上用

| | 需求 |
|---|---|
| 聊天、上網、檔案 | Android 11 以上 |
| 操作手機 App | Android 12 以上；**建議 Android 14+**（背景螢幕有自己的焦點，不影響你在主螢幕打字） |
| Linux 沙箱 | arm64 裝置 |

不確定手機是否相容？執行設定 › 復原與修復 › **相容性自檢**，再從關於 › 回報問題複製診斷資訊。Poem 問題回報位址尚未設定。

## 隱私與安全

- 模型請求傳送至已設定的服務商。帳號登入、遠端連線和同步使用已設定的 Happy Relay 服務；共享的資料取決於啟用的功能。
- 本機金鑰使用 Android Keystore 加密；共享前請檢查已啟用的同步與遠端功能。Poem 發布來源尚未設定。
- 自動操作第三方 App 和網站可能違反它們的使用條款，請自行判斷。重要的事用詢問模式，並檢查結果。詳見[免責聲明](../disclaimer.md)。

<details>
<summary><b>常見問題</b></summary>

**無線偵錯自己關掉了？** Android 在換 Wi-Fi、重新開機後會關掉它。Poem 會在你允許的前提下自己打開；連不上就回到「設定手機操作」重新配對。

**系統裡找不到無線偵錯？** 有的手機系統拿掉了這一項，可以用電腦透過 USB 啟動手機助手，見[設定指南](../setup-guide.md)。

**有的頁面讀不到、截不到？** 付款、輸入密碼這類頁面禁止截圖，Poem 會請你接手。

**能用自己電腦上跑的模型嗎？** 可以，服務商選「自定義」，填區域網路位址即可。

**App 有繁體中文介面嗎？** 有。介面有繁體中文、簡體中文、英文、阿拉伯語、日文、韓文、西班牙文、葡萄牙文、俄文和印尼文，跟隨系統語言，也可以在 設定 › 語言 裡切換。

**更新從哪來？** Poem 倉庫與發布來源暫未設定，使用提供的 Poem APK 或本機建置；目前無法自動下載發布套件。

更多問答見[常見問題](../faq.md)。

</details>

## 社群與貢獻

- **文件**：全部文件和閱讀順序見[文件目錄](../README.md)
- **回報問題**：從關於 › 回報問題複製診斷資訊，透過約定管道提供；公開聯絡方式及 Issue 位址暫未設定。
- **參與貢獻**：為某個 App、網站補一份使用知識（純文字，不用寫程式），或者貢獻程式碼，見[貢獻指南](../../.github/CONTRIBUTING.zh-CN.md)

## 授權條款

[Apache-2.0](../../LICENSE) · [NOTICE](../../NOTICE) · [第三方元件](../../licenses/THIRD_PARTY_NOTICES.md)
