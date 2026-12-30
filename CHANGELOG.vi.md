# Nhật ký thay đổi

Những gì thay đổi qua từng bản phát hành của protunel, viết cho người dùng.
Định dạng theo [Keep a Changelog](https://keepachangelog.com/vi/1.1.0/), số
phiên bản theo [Semantic Versioning](https://semver.org/lang/vi/). Bản tiếng
Anh: [CHANGELOG.md](CHANGELOG.md). Các bản trước 0.10.0 xem ở
[trang release trên GitHub](https://github.com/vrykolakas166/protunel/releases).

## [Unreleased]

## [0.15.1] - 2026-12-30

### Sửa lỗi

- Terminal: khi mở nhiều shell trong một tab, shell nào có khung bị đổi kích thước lúc còn đang kết nối thì vẽ sai vị trí con trỏ và các lệnh dài.
- Terminal: khi gõ đồng thời, câu trả lời của terminal cho chương trình trong một khung (ví dụ vị trí con trỏ) bị gửi tới mọi shell, có thể chèn ký tự lạ vào các shell khác. Click chuột trong một chương trình giờ cũng chỉ tác động tới khung đó.

## [0.15.0] - 2026-12-29

### Nổi bật

- Một công tắc "Truy cập mạng nội bộ" thay cho bảng Router ở chế độ Đầy đủ. Mỗi kết nối SSH hoặc VPN giờ khai báo các mạng mà nó dẫn tới: dải địa chỉ và tên miền (gồm cả tên miền con). Mạng hẹp nhất được ưu tiên nên không còn phải sắp thứ tự quy tắc.
- Trên Windows, công tắc này mở các mạng đó cho mọi ứng dụng mà không cần cấu hình trong ứng dụng (TCP qua IPv4). Tính năng này cần dịch vụ mạng của protunel, cài một lần với quyền quản trị. Khi chưa có dịch vụ, trình duyệt và ứng dụng dùng proxy của Windows vẫn dùng được, và protunel sẽ đề nghị mở cho mọi ứng dụng.
- Trên Linux, công tắc này cũng mở mạng nội bộ cho mọi ứng dụng (gói .deb, .rpm và Arch). Chỉ cần mật khẩu quản trị khi cài gói, và một lần cho mỗi tên miền hoặc dải IP công cộng; không hỏi lại khi bật; sau khi tắt không có gì chạy ngầm. Bản AppImage không có công tắc: ứng dụng vẫn dùng địa chỉ hiện ở cửa sổ chính như trước.
- Simple mode có màn hình mới, cho biết trang nội bộ có thật sự mở được hay không: đang kết nối, đã sẵn sàng, một số trang chưa mở được, hoặc chưa mở được trang nào, thay vì vẫn xanh khi mọi máy chủ đều hỏng. Khi có lỗi, protunel nói rõ cần làm gì và sao chép sẵn chi tiết để gửi quản trị viên.
- Trong Simple mode, "Có trang không mở được?" kiểm tra địa chỉ bạn dán vào: có thuộc mạng nội bộ không, máy chủ của nó đã kết nối chưa, và trang có trả lời không.

### Cải thiện

- Ở chế độ Đầy đủ, bật truy cập mạng nội bộ không còn tự kết nối mọi VPN. Mỗi VPN kết nối khi có ứng dụng cần tới mạng của nó. Muốn VPN sẵn sàng trước, bật "Kết nối VPN khi mở protunel" trong Cài đặt › Mạng.
- VPN đang lỗi hoặc đang thử lại có nút kết nối lại ngay, không phải chờ lần thử tiếp theo.
- Chế độ Đơn giản hiển thị và thêm VPN giống chế độ Đầy đủ. Nếu mạng nội bộ chỉ đi qua VPN thì không còn công tắc chính, chỉ cần công tắc của từng VPN.
- Quy tắc router được chuyển vào các kết nối ở lần mở đầu tiên của phiên bản này. protunel liệt kê một lần những gì không chuyển được: regex, wildcard ở giữa tên, quy tắc cho một cổng riêng, chặn kết nối, quy tắc đang tắt và tuyến mặc định đi qua một kết nối. Bản sao cấu hình cũ được giữ trong thư mục backups.
- Cài đặt có thêm trang Mạng: các mạng luôn đi thẳng, địa chỉ SOCKS5 cho ứng dụng có thiết lập proxy riêng, và các kết nối gần đây kèm đường đi của chúng.
- Khi công tắc mở mạng cho mọi ứng dụng, tên miền và dải IP công cộng cần quản trị viên duyệt một lần. protunel liệt kê các mục đang chờ và hỏi chung một lượt. Dải IP nội bộ như 10.0.0.0/8 không cần duyệt.
- Khi lưu một mạng đang thuộc kết nối khác, protunel hỏi trước khi chuyển.
- Form tunnel không còn tùy chọn cổng SOCKS5 riêng cho từng tunnel. Tunnel đang có cổng riêng vẫn giữ cho tới khi bạn tắt.
- Trình cài đặt Windows (.exe) có thêm trang Options: cài dịch vụ mạng và chọn plugin OpenVPN, FortiGate; protunel tải các plugin này ở lần mở đầu tiên. Bản .msi cài dịch vụ mạng cho mọi người dùng trên máy.
- Sau khi chuyển sang mạng khác, chẳng hạn từ dây mạng sang Wi-Fi, tunnel tự kết nối lại sau khoảng 10 giây thay vì một phút.
- Đã bỏ tính năng "Ứng dụng qua router"; công tắc mới thay thế tính năng này.
- Khi cổng cục bộ của protunel đang bị chiếm, cửa sổ chính báo rõ, có nút Thử lại và giữ nguyên cổng bạn đã chọn.
- Trên Hyprland, các dòng protunel đưa ra để dán khớp với tệp cấu hình bạn đang dùng: hyprland.lua hoặc hyprland.conf.
- Cài đặt › Sao lưu có thêm "Xóa toàn bộ dữ liệu": xóa mọi kết nối, mật khẩu đã lưu và cài đặt trên máy, rồi mở lại protunel như mới cài.
- Trong Simple mode, công tắc mở mạng nội bộ cho cả các chương trình ngoài trình duyệt, nếu máy đã cài dịch vụ mạng protunel. Tên miền nội bộ cần quyền quản trị viên một lần, được hỏi khi bạn bật công tắc.
- Trong Simple mode, thiết lập từ tệp của quản trị viên chỉ còn một bước: mở tệp hoặc kéo tệp vào cửa sổ, nhập passphrase, rồi mạng nội bộ tự bật. Chủ đề và ngôn ngữ của bạn được giữ nguyên.
- Trình gỡ cài đặt trên Windows nay ghi rõ ô đánh dấu sẽ xóa gì: kết nối, mật khẩu, cài đặt và plugin.

- Xóa một workspace, hoặc thay nó bằng các tab đang mở, giờ có hỏi lại.
- Phím Esc đóng hộp thoại trên cùng, và chỉ hộp thoại đó.
- Khi xuất cấu hình, mạng và thiết lập chung của VPN được kèm theo, trừ khi bạn chọn "Chỉ plugin".

### Sửa lỗi

- Khi VPN cần đăng nhập hoặc gặp khóa máy chủ lạ, cửa sổ giờ tự hiện lên nếu protunel đang ở khay hệ thống. Trước đây câu hỏi chờ mà không ai thấy cho tới khi hết hạn.
- Sau khi bạn hủy câu hỏi về chứng chỉ VPN, câu hỏi đó không hiện lại cho tới khi mở lại protunel.
- Thoát hoặc cập nhật protunel không còn làm mất nội dung chưa lưu trong trình sửa tệp: ứng dụng hỏi trước.
- Nhập tệp được xuất mà không có quy tắc router hoặc cài đặt không còn thay phần của bạn bằng phần trống.
- Khi máy chủ VPN từ chối mật khẩu, cửa sổ đăng nhập mở lại giờ nói rõ lý do.
- VPN bị từ chối đăng nhập không còn tự đăng nhập lại theo từng kết nối tới mạng của nó, hoặc mỗi lần một tunnel SSH đi qua nó thử lại, việc có thể làm khóa tài khoản. VPN chờ đến khi bạn kết nối lại hoặc đổi cài đặt của nó.
- Gỡ bản .exe có tích ô xóa dữ liệu ứng dụng vẫn để lại mật khẩu trong kho thông tin đăng nhập của Windows. Giờ các mật khẩu này cũng được xóa. Với bản .msi, hãy dùng "Xóa toàn bộ dữ liệu" trước khi gỡ.
- Gỡ protunel sau khi app bị tắt đột ngột có thể để proxy của Windows trỏ vào protunel, khiến trình duyệt mất mạng.
- Cổng cục bộ của protunel có thể bị đóng với lỗi "Address already in use" sau khi chuyển giữa chế độ Đơn giản và Đầy đủ hoặc nhập cấu hình.
- Trên Linux, protunel không mở được nếu màn hình không có khay hệ thống, chẳng hạn GNOME chưa cài tiện ích AppIndicator, hoặc khi nó khởi động trước thanh khay lúc đăng nhập. Giờ protunel vẫn mở, và biểu tượng khay hiện ra khi có khay.

## [0.14.6] - 2026-12-21

### Sửa lỗi

- Trang web trong mạng của VPN không mở được bằng địa chỉ IP trên một số trình duyệt (kết nối đi trực tiếp rồi hết thời gian chờ), dù SSH tới cùng máy chủ đó vẫn hoạt động.

## [0.14.5] - 2026-12-17

### Cải thiện

- Cài đặt và cập nhật plugin VPN giờ tiếp tục chạy ngầm, với tiến độ ở thanh dưới của cửa sổ chính.

### Sửa lỗi

- Plugin VPN đã cài (OpenVPN, FortiGate SSL VPN) không khởi chạy được vì lỗi kiểm tra tệp.

## [0.14.4] - 2026-12-16

### Sửa lỗi

- Nhập lại tệp profile VPN bị lỗi giữa chừng không còn khiến VPN ngừng kết nối hoặc các quy tắc định tuyến chỉ thay đổi một phần.

## [0.14.3] - 2026-12-14

### Sửa lỗi

- Gợi ý lệnh mờ trong terminal không còn bị cắt mất: gợi ý dài tiếp tục ở dòng dưới, gợi ý vẫn không đủ chỗ kết thúc bằng "…".

## [0.14.2] - 2026-12-14

### Cải thiện
- Bộ cài đặt Windows có icon và hình ảnh riêng; trình gỡ cài đặt cũng có icon riêng.

## [0.14.1] - 2026-12-14

### Sửa lỗi
- Hành động mặc định Chặn giờ cũng chặn địa chỉ trong mạng của VPN khi không có quy tắc nào khớp.
- Tên miền đi qua VPN giờ chỉ dùng máy chủ DNS của VPN đó. Nếu tra cứu thất bại, kết nối dừng thay vì dùng DNS của máy tính.
- Quy tắc mạng VPN giờ tra cứu tên bằng DNS của VPN đó, để kết quả DNS công khai không bỏ qua quy tắc.
- Plugin VPN bị thu hồi hoặc bị thay đổi sẽ không chạy; ứng dụng hiển thị lý do.

## [0.14.0] - 2026-12-14

### Nổi bật
- Kết nối FortiGate SSL VPN: cài plugin FortiGate trong Cài đặt › Plugin, rồi thêm VPN với gateway, port và tài khoản của bạn. Chạy trên Windows và Linux.
- Hộp thoại mật khẩu VPN có nút hiện mật khẩu và ghi nhớ mật khẩu trừ khi bạn bỏ chọn.

### Cải thiện
- Khi tắt VPN đang được tunnel SSH sử dụng, xem các kết nối sẽ dừng và xác nhận trước khi ngắt kết nối tất cả.
- Tạo VPN bằng cách điền thông tin khi plugin không cần tệp profile. Xem và tin cậy chứng chỉ máy chủ chưa quen thuộc, hoặc kiểm tra chứng chỉ đã thay đổi trước khi quên mã pin đã lưu.

## [0.13.0] - 2026-12-09

### Điểm nổi bật
- **Plugin VPN.** Kết nối mạng OpenVPN ngay trong protunel, không cần cài ứng dụng OpenVPN: chọn Mới › VPN mới… (hoặc thả tệp `.ovpn` vào cửa sổ): plugin được cài từ thư viện plugin của protunel ngay trong bước đó. Mỗi VPN có công tắc riêng phía trên danh sách tunnel, chạy được nhiều VPN cùng lúc, và quy tắc router (thêm sẵn từ các mạng trong profile khi nhập) quyết định lưu lượng nào đi qua VPN nào. Máy chủ trong mạng của chính VPN được truy cập qua VPN mà không cần quy tắc nào. Chạy trên Windows và Linux, phần còn lại của máy không bị thay đổi: không tạo card mạng, không cần quyền quản trị.
- **Đăng nhập VPN và cấu hình cho cả nhóm.** VPN cần mật khẩu hoặc mã một lần sẽ hiện hộp đăng nhập, có thể ghi nhớ mật khẩu. Tên nội bộ được phân giải qua DNS của chính VPN (hoặc DNS bạn đặt trong cài đặt VPN). Tệp cấu hình xuất ra có thể mang theo plugin và VPN mà không kèm profile hay mật khẩu của ai: người nhập được cài plugin tự động và thêm profile của mình bằng "Thiết lập", kể cả ở Simple mode. Tunnel SSH tới máy chủ trong mạng của VPN (có quy tắc router gửi mạng đó qua VPN) cũng kết nối qua VPN, kể cả khi router đang tắt.

### Cải thiện
- Simple mode liệt kê các VPN, mỗi VPN một công tắc, tách riêng khỏi Mạng nội bộ: thêm bằng VPN mới, nhập profile của bạn, và các VPN bạn để bật sẽ tự kết nối lại khi mở protunel.
- Nút Thêm tunnel giờ là **Mới**: tạo tunnel SSH hoặc VPN mới (plugin được cài từ thư viện ngay trong bước đó). Thả tệp profile VPN vào cửa sổ cũng nhập được. VPN mang tên tệp profile; nếu tên đã được dùng, bạn có thể thay profile của VPN hiện có hoặc giữ cả hai VPN. Bạn cũng có thể đổi tên VPN.
- protunel giờ ghi nhật ký hoạt động của tunnel, VPN và router (`logs/protunel.log` trong thư mục dữ liệu của ứng dụng, không bao giờ kèm mật khẩu hay khóa), để xem lại khi kết nối gặp sự cố.

### Sửa lỗi
- Terminal (Linux): bấm chuột giữa vào tab để đóng không còn dán nội dung vào shell đang chạy. Bấm chuột giữa vào shell sẽ dán như chuột phải, và vẫn hỏi trước khi gửi nhiều dòng tới mọi shell khi gõ đồng thời.

## [0.12.2] - 2026-12-02

### Điểm nổi bật
- Terminal: **Phóng khung đang dùng**. Trong tab có nhiều shell, khung bạn đang gõ sẽ to lên (mặc định 50%), các khung khác thu lại nhường chỗ, chuyển động mượt khi bạn chuyển qua lại. Khi gõ đồng thời, các khung giữ nguyên kích thước. Bật và chỉnh mức phóng trong Cài đặt › Terminal.
- Tính năng mới tự giới thiệu một lần, đúng lúc nó có ích, bằng một gợi ý ngắn để bật ngay hoặc bỏ qua. Cài đặt › Giới thiệu cho hiện lại các gợi ý.

### Sửa lỗi
- Windows: cài bản cập nhật không còn làm ứng dụng đứng hình mà installer không chạy. Nếu vẫn có lỗi, ứng dụng vẫn dùng được và báo lỗi.

## [0.12.0] - 2026-12-01

### Cải thiện
- Terminal: dùng nhiều tab cùng lúc dễ hơn. Các tab co lại trước khi thanh tab phải cuộn, tab đang dùng luôn được cuộn vào tầm nhìn, lăn chuột để cuộn thanh tab, và mép mờ dần khi còn tab bị khuất.
- Terminal: nút ở cuối thanh tab liệt kê mọi tab đang mở, có ô lọc, địa chỉ từng shell, trạng thái của shell đang chọn, kèm chuông khi tab ngoài tầm nhìn có thông báo.
- Terminal: nhiều tab cùng một máy chủ được đánh số (“web”, “web (2)”), và chú thích của tab hiện user@host của từng khung.
- Terminal: tab đang dùng liền một khối với các khung bên dưới; các tab khác mờ hơn và có viền.

### Sửa lỗi
- Terminal: khi mở nhiều shell, một khung có thể chuyển hẳn sang kiểu vẽ chữ khác, hoặc hiện ký tự sai màu cho tới khi vẽ lại.
- Hộp thoại đóng lại thì trả bàn phím về đúng chỗ đang dùng trước đó, và phím gõ không còn lọt vào shell phía sau hộp thoại vừa mở.

## [0.11.0] - 2026-11-26

### Cải thiện
- Terminal: khi chưa có tab nào, có thể kéo máy chủ từ thanh bên thả vào bất kỳ chỗ nào của vùng trống để mở. Bỏ nút + trên thanh tab (chỉ nhảy tới ô tìm máy chủ); Ctrl+Shift+K vẫn làm việc đó.
- **Tên đã có?** Khi tải lên hoặc sao chép giữa hai máy chủ, mọi tên đã có được liệt kê trong một bảng, mặc định **Bỏ qua**: chọn **Ghi đè** hoặc **Giữ cả hai** (lưu thành “tên (1)”) cho từng tên, hoặc đặt cho tất cả một lần. Dòng bị bỏ qua trong danh sách truyền cũng có nút Ghi đè và Giữ cả hai.
- **Truyền thư mục không dừng vì một tệp lỗi**: dòng truyền cho biết bao nhiêu tệp đã xong và liệt kê các tệp lỗi (có thể sao chép danh sách để đi sửa). Sửa nguyên nhân (kết nối lại shell nếu mất kết nối), rồi bấm **Thử lại** trên dòng đó, kể cả lượt đã hủy: tệp đã xong được giữ nguyên, phần còn lại được gửi lại tới đúng máy chủ cũ, tệp đang dở sẽ chép lại từ đầu. Nút truyền tệp của popup đếm số lượt lỗi cho tới khi bạn xóa chúng.
- Popup tệp có **Quay lại / Tiến tới** (Alt+← / Alt+→, qua các thư mục đã mở từ lúc mở popup) và nút **đánh dấu**: đánh dấu thư mục theo từng máy chủ (lưu cùng host, đi theo khi xuất cấu hình) và quay lại các thư mục gần đây của máy chủ, vẫn còn cả sau khi đã đóng cửa sổ terminal.
- **Ctrl+T** ở cửa sổ chính mở terminal và ẩn cửa sổ chính, chỉ một bước.
- Nhấp chuột phải vào máy chủ ở thanh bên của terminal, hoặc vào khung shell, rồi chọn **Sửa máy chủ…** để sửa ngay, không cần quay lại cửa sổ chính. Đổi thông tin kết nối của máy chủ đang dùng sẽ kết nối lại các shell của nó.
- **Thanh trạng thái** ở dưới cửa sổ chính: lưu lượng của mọi tunnel đang kết nối, và phiên bản hoặc bản cập nhật đang chờ.
- **Đóng xuống khay hệ thống** (Cài đặt › Chung, bật mặc định): tắt đi thì đóng cửa sổ chính là thoát protunel, có hỏi xác nhận trước.
- **Menu khay hệ thống** gọn lại khi có nhiều tunnel: tunnel đang chạy ở trên, rồi 5 tunnel dùng gần nhất, rồi **Tất cả tunnel** với mỗi nhóm một menu con. Thêm Mở terminal, công tắc Router và Ngắt tất cả.
- **Làm lại hướng dẫn**: ngắn hơn, theo đúng thứ tự thiết lập (thêm tunnel, đăng nhập, jump host, nhóm, port forward, rồi Router). Hướng dẫn terminal chỉ việc cần làm trước khi chưa mở shell nào, và mời xem phần khung và tệp khi shell đầu tiên đã mở.
- Chế độ Đơn giản nói rõ cần làm gì khi công tắc đang tắt; trên Linux nhắc ngay từ đầu bước cài đặt trình duyệt một lần.
- Thanh máy chủ bên trái của terminal **đổi được độ rộng**: kéo cạnh phải (nhấp đúp để về độ rộng mặc định).

### Sửa lỗi
- Bảng tệp: xóa, đổi tên, tạo tệp/thư mục và lưu chỉ thực hiện trên máy chủ mà bảng đang hiển thị; tên đang gõ để đổi bị bỏ khi chuyển sang thư mục khác; tệp không phải UTF-8 hợp lệ mở ở chế độ chỉ đọc thay vì bị hỏng khi lưu; tệp đang tải lên, sao chép hoặc lưu được giữ riêng tư cho tới khi xong; danh sách truyền vừa với bảng nhỏ; bổ sung các thông báo lỗi còn thiếu.
- Linux: ứng dụng không còn bị tắt đột ngột khi nhiều tunnel kết nối hoặc ngắt cùng lúc (ví dụ mở nhiều shell một lúc). Các mục bật/tắt trên khay hệ thống giờ hiện dấu ✓ trước tên.
- Danh sách truyền tệp và tiến độ trong popup tệp chỉ hiện các lượt truyền của máy chủ đó, và nút **Xóa mục đã xong** chỉ xóa các lượt đó; trước đây mọi popup đang mở đều hiện (và xóa) tất cả.
- Popup tệp ngừng thao tác trên tệp của máy chủ cũ khi host được sửa để trỏ tới máy chủ khác, và đề nghị tải lại trên máy chủ mới; các lượt truyền đã xếp hàng trước khi sửa không còn chạy trên máy chủ mới.
- Lưu tệp bị từ chối khi tệp đã bị người khác sửa kể cả khi kích thước và thời gian trông như cũ, hai editor trên cùng một tệp không còn ghi đè nhau, và tệp không thể thay an toàn sẽ hỏi trước khi ghi trực tiếp.
- Ghi đè, tải về và hủy an toàn hơn: ghi đè giữ tệp cũ cho đến khi tệp mới chép xong, tải về không chiếm tên vừa xuất hiện trong lúc tải, và hủy tải không để lại gì.
- Các popup cùng máy chủ tự làm mới cho nhau sau khi xóa, đổi tên, tạo mới hay dán; upload xong không còn kéo popup về thư mục vừa rời, và giữ nguyên bộ lọc lẫn vị trí cuộn.
- Tệp thả từ hệ thống chỉ vào danh sách của popup ngay dưới con trỏ, không xuyên qua hộp thoại hay vào thư mục phía sau tệp đang mở.
- Mở popup thứ chín chỉ đóng đúng popup đã được hỏi, tệp mở chậm không còn giành bàn phím của popup khác, và Thử lại trên popup mở lúc chưa kết nối sẽ tìm đúng thư mục home.
- Sao chép giữa hai máy chủ bỏ qua ssh config của máy nguồn, hai lượt sao chép vào cùng một tên không còn trộn lẫn, sao chép đi vòng qua máy này không thể chép một thư mục vào chính nó, và symlink bị bỏ qua được báo thay vì hiện là xong.

## [0.10.0] - 2026-11-24

### Điểm nổi bật

#### Tệp của máy chủ bạn đang mở
- **Bảng tệp cho từng shell**: biểu tượng thư mục trên đầu khung (hoặc **Ctrl+Shift+O**) mở tệp của máy chủ đó qua SFTP, dùng chung kết nối của shell. Bảng mở ngay thư mục hiện tại của shell khi prompt hoặc shell cho biết.
- Bảng nổi, vẫn gõ shell bình thường khi đang mở: kéo đi đâu cũng được hoặc để nó **bám vào góc** khung, đổi kích thước từ mọi cạnh, **phóng to** bằng nhấp đúp lên tiêu đề. Mỗi shell một bảng, tiêu đề luôn ghi `user@host`.
- Duyệt, tạo, đổi tên, xóa (đếm trước những gì sẽ mất; xóa nhiều thì phải gõ tên để xác nhận), sao chép, cắt và dán, thuộc tính, lọc.
- **Sửa tệp văn bản** tới 2 MB ngay tại chỗ (Ctrl+S; nếu ai đó đã sửa tệp trong lúc đó, bạn sẽ được hỏi trước), xem phần cuối của log lớn, xem trước ảnh.
- **Tải lên** bằng cách thả tệp hoặc thư mục vào bảng, **tải về** thư mục Downloads, hoặc **Tải về thư mục…** (mũi tên cạnh nút Tải về), nhớ nơi bạn lưu lần trước. Không ghi đè gì mà không hỏi; việc truyền tệp vẫn chạy khi đóng bảng.

#### Sao chép giữa các máy chủ
- **Kéo hàng** từ bảng này sang bảng khác, hoặc thả vào một thư mục. Cùng máy chủ thì thả là di chuyển (giữ **Ctrl** để sao chép); sang máy chủ khác thì luôn là sao chép. **Sao chép** ở một bảng rồi **Dán** ở bảng khác cũng được.
- Khi máy chủ A đăng nhập được vào máy chủ B bằng khóa, tệp đi **thẳng từ A sang B** (rsync, hoặc scp với một tệp), có kiểm tra theo khóa máy chủ đã tin cậy của B trong protunel. Nếu không, tệp đi qua máy này, và bảng đề nghị gõ sẵn `ssh-copy-id` vào shell của A (bạn tự nhấn Enter) để lần sau sao chép trực tiếp.

#### Kéo tệp ra Windows
- Trên Windows, kéo hàng ra khỏi cửa sổ thả vào Explorer, Desktop hoặc ứng dụng nào nhận tệp. Tải về bắt đầu khi thả, hiện trong hộp tiến trình của Explorer và hàng đợi của bảng, không giới hạn kích thước, hủy được từ cả hai phía mà không để lại tệp dở.

#### Nhóm
- Xếp máy chủ vào **nhóm**: danh sách tunnel và danh sách máy chủ của terminal hiện chúng thành từng mục. Đổi tên hoặc bỏ nhóm từ menu của mục; mở cả nhóm trong một tab chia đều. **Ctrl+nhấp** vào tiêu đề nhóm để thu gọn hoặc mở rộng tất cả các nhóm.
- **Nhập từ WinSCP** (Cài đặt › Sao lưu): chọn `WinSCP.ini`, xem trước, nhập. Thư mục thành nhóm, mật khẩu đã lưu đi thẳng vào kho mật khẩu của hệ thống, jump host được khớp hoặc tạo một lần. Khóa máy chủ không được nhập: bạn vẫn xác nhận từng máy chủ ở lần kết nối đầu như mọi khi.

### Cải tiến
- Đóng khung, tab hoặc cửa sổ terminal khi bảng tệp còn thay đổi chưa lưu giờ sẽ hỏi trước.
- Hướng dẫn nhanh giới thiệu thêm nhóm, nhập từ WinSCP và bảng tệp.
- Chữ tiếng Việt giờ dùng đúng phông của ứng dụng cho mọi chữ cái (trước đây chữ có dấu bị lấy phông hệ thống giữa chừng).
- Hộp chọn tệp, lỗi "không phải tệp cấu hình protunel" khi nhập và thông báo kết nối lại hiện theo ngôn ngữ của ứng dụng.
- Cài đặt, danh sách máy chủ đã tin cậy và các tệp khác của ứng dụng được ghi nguyên vẹn một lần, nên ứng dụng bị tắt ngang lúc đang lưu không còn làm hỏng tệp.

### Sửa lỗi
- Nhập cấu hình có jump host được nhập thành bản sao khiến các máy chủ đi qua nó vẫn trỏ về jump host gốc.
- Kết nối cùng một tunnel từ hai nơi cùng lúc (router, khay hệ thống, terminal) có thể khởi động nó hai lần.
- Lưu cài đặt từ cửa sổ chính và cửa sổ terminal gần như cùng lúc có thể làm mất một trong hai thay đổi.
- Một chế độ "Đơn giản / Đầy đủ" không hợp lệ trong tệp cài đặt hoặc cấu hình được nhập giờ bị bỏ qua thay vì làm hỏng lựa chọn chế độ.
- Cập nhật thư viện SSH theo một cảnh báo bảo mật (RUSTSEC-2026-0492).
