# Câu hỏi thường gặp

Viết cho protunel 0.15. Bản tiếng Anh: [faq.md](faq.md).

- [Bắt đầu](#bắt-đầu)
- [Mạng nội bộ](#mạng-nội-bộ)
- [Trình duyệt, database và công cụ dòng lệnh](#trình-duyệt-database-và-công-cụ-dòng-lệnh)
- [VPN](#vpn)
- [Tunnel SSH](#tunnel-ssh)
- [Chế độ Đơn giản](#chế-độ-đơn-giản)
- [Dành cho quản trị viên](#dành-cho-quản-trị-viên)
- [Terminal](#terminal)
- [Tệp trên máy chủ](#tệp-trên-máy-chủ)
- [Mật khẩu và bảo mật](#mật-khẩu-và-bảo-mật)
- [Sao lưu và chuyển máy](#sao-lưu-và-chuyển-máy)
- [Cập nhật và gỡ cài đặt](#cập-nhật-và-gỡ-cài-đặt)
- [Linux](#linux)
- [Xử lý lỗi](#xử-lý-lỗi)

## Bắt đầu

### protunel dùng để làm gì?

- Mở trang web, database và máy chủ nội bộ qua SSH hoặc VPN, từ mọi ứng dụng trên máy.
- Mở terminal SSH và quản lý tệp trên các máy chủ đó.

### Nên chọn chế độ Đơn giản hay Đầy đủ?

- **Đơn giản**: bạn chỉ cần mở trang nội bộ, và quản trị viên đã gửi cho bạn một tệp cấu hình.
- **Đầy đủ**: bạn tự tạo kết nối, hoặc cần terminal, tệp, port forward.

Đổi lại bất cứ lúc nào ở Cài đặt › Chung › Chế độ sử dụng.

### Tôi vừa cài ở chế độ Đầy đủ, làm gì trước?

1. Bấm **Mới** và chọn **Tunnel SSH mới** hoặc **VPN mới…**.
2. Ở ô các mạng mà kết nối dẫn tới, ghi mỗi dòng một dải địa chỉ hoặc tên miền, ví dụ `10.20.0.0/16` và `corp.example`.
3. Bật **Truy cập mạng nội bộ** ở cửa sổ chính.
4. Mở trang nội bộ như bình thường.

### Có cần quyền quản trị không?

| Việc | Windows | Linux (gói cài đặt) |
| --- | --- | --- |
| Cài protunel | Chỉ khi cài dịch vụ mạng, hoặc dùng bản `.msi` | Có |
| Bật, tắt công tắc | Không | Không |
| Tên miền hoặc dải IP công cộng mới | Một lần cho mỗi mục | Một lần cho mỗi mục |

Không có dịch vụ mạng trên Windows, trình duyệt và ứng dụng dùng proxy của Windows vẫn vào được mạng nội bộ.

### Windows ghi "Unknown publisher" khi hỏi quyền, có sao không?

protunel chưa ký số nên Windows không hiện tên nhà phát hành. Chỉ đồng ý khi bạn tải bộ cài từ [trang Releases](https://github.com/vrykolakas166/protunel/releases/latest) và chính bạn vừa thực hiện thao tác đó.

## Mạng nội bộ

### Công tắc "Truy cập mạng nội bộ" làm gì?

Nó đưa các mạng bạn đã khai báo qua đúng tunnel hoặc VPN. Mọi thứ khác vẫn đi thẳng ra Internet như trước. Khi tắt công tắc hoặc thoát protunel, máy trở lại như cũ.

### Khác gì một phần mềm VPN thông thường?

protunel chỉ chuyển hướng những mạng bạn khai báo, và dùng được nhiều tunnel, nhiều VPN cùng lúc. protunel không đưa toàn bộ lưu lượng Internet qua một kết nối.

### Khai báo mạng thế nào?

| Ghi | Nghĩa là |
| --- | --- |
| `10.20.0.0/16` | Cả dải địa chỉ |
| `10.20.5.7` | Một địa chỉ |
| `corp.example` | Tên miền này và mọi tên miền con |

Không dùng được regex, `*` ở giữa tên, hoặc số cổng.

### Hai kết nối có mạng chồng nhau thì sao?

Mạng hẹp nhất được ưu tiên: `10.20.5.0/24` thắng `10.20.0.0/16`, `git.corp.example` thắng `corp.example`. Không có thứ tự nào phải sắp.

### Hai công ty cùng dùng `10.0.0.0/24` thì sao?

Mỗi mạng chỉ thuộc một kết nối. Bạn có hai cách:

- Khai báo hẹp hơn: ghi từng địa chỉ cần dùng vào đúng kết nối.
- Với máy chủ SSH, dùng [port forward](#port-forward-dùng-khi-nào) cho mạng còn lại.

### Làm sao để một địa chỉ không bao giờ đi qua tunnel hoặc VPN?

Thêm địa chỉ đó vào Cài đặt › Mạng › **Luôn đi thẳng**. Một mạng hẹp hơn khai báo ở kết nối vẫn được ưu tiên.

### Vì sao có mạng ghi "cần quản trị viên duyệt"?

Tên miền và dải IP công cộng cần quản trị viên của máy duyệt một lần, để một chương trình lạ không thể lặng lẽ chuyển hướng chẳng hạn trang ngân hàng của bạn. Bấm **Duyệt** và kiểm tra danh sách trước khi đồng ý. Trong lúc chờ, các mạng khác vẫn chạy.

Không cần duyệt: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`, và tên miền kết thúc bằng `.internal` hoặc `.home.arpa`.

### Vì sao một mạng bị ghi "bỏ qua"?

Dòng đó ghi rõ lý do:

- Máy đã nằm sẵn trong mạng đó, ví dụ bạn đang ở văn phòng.
- Mạng lớn hơn `/8`.
- Mạng dùng IPv6.
- Dải địa chỉ dành riêng, hoặc đã vượt giới hạn số mạng.

### Những gì chưa hỗ trợ?

UDP, ping (ICMP) và IPv6 qua công tắc. `ping` không trả lời không có nghĩa là máy chủ không vào được: hãy thử mở đúng cổng của dịch vụ.

### Các quy tắc router cũ của tôi đâu?

Lần đầu mở bản 0.15 ở chế độ Đầy đủ, protunel chuyển chúng vào từng kết nối và hiện một lần danh sách những gì không chuyển được. Bản sao cấu hình cũ nằm trong thư mục `backups` của [thư mục dữ liệu](#dữ-liệu-và-log-nằm-ở-đâu).

## Trình duyệt, database và công cụ dòng lệnh

### DBeaver, pgAdmin, DataGrip… kết nối thế nào?

Khi cửa sổ chính ghi "Mọi ứng dụng trên máy này đều truy cập được", nhập thẳng địa chỉ nội bộ của database, ví dụ `10.20.5.7:5432`. Bỏ phần SSH và Proxy trong ứng dụng.

Nếu không có công tắc (AppImage) hoặc chưa cài dịch vụ mạng trên Windows, đặt proxy SOCKS5 trong ứng dụng là `127.0.0.1`, cổng `1090`. Xem cổng thật ở Cài đặt › Mạng.

### Ứng dụng không có thiết lập proxy và máy không có công tắc?

Tạo một port forward trên tunnel, rồi cho ứng dụng kết nối tới `127.0.0.1` và cổng cục bộ đó.

### Dùng với `curl`, `git`?

Khi công tắc mở cho mọi ứng dụng thì không cần thêm gì. Nếu không, chỉ định proxy:

```sh
curl --socks5-hostname 127.0.0.1:1090 https://wiki.corp.example
git -c http.proxy=socks5h://127.0.0.1:1090 clone https://git.corp.example/app.git
```

Dùng `--socks5-hostname` và `socks5h`, không dùng `--socks5` và `socks5`: tên nội bộ phải do máy chủ phân giải.

### Trang mở được bằng địa chỉ IP nhưng không mở được bằng tên?

- Thêm tên miền đó vào các mạng của kết nối. Chỉ khai báo dải IP thường không đủ.
- Nếu tên miền đang chờ duyệt, bấm **Duyệt**.
- Nếu trình duyệt được đặt luôn dùng DNS bảo mật riêng (Secure DNS, DNS over HTTPS), thêm ngoại lệ cho tên nội bộ hoặc tắt nó.
- Nếu là VPN, kiểm tra ô máy chủ DNS trong cài đặt của VPN.

### Máy tôi đã có proxy hoặc PAC của công ty thì sao?

Trình duyệt có thể gửi cả trang nội bộ cho proxy đó và không đi qua protunel. Thêm các tên miền nội bộ vào danh sách bỏ qua proxy của công ty. Trường hợp này chưa được thử kỹ.

## VPN

### Hỗ trợ VPN nào?

OpenVPN (tệp `.ovpn`) và FortiGate SSL VPN, dưới dạng plugin. protunel tự tải plugin khi bạn thêm VPN, và kiểm tra chữ ký trước khi chạy.

### Thêm VPN thế nào?

- **OpenVPN**: bấm **Mới** › **VPN mới…** và chọn tệp, hoặc kéo tệp `.ovpn` vào cửa sổ. Các mạng ghi trong tệp được thêm sẵn.
- **FortiGate**: điền địa chỉ gateway, tên đăng nhập, mật khẩu và các mạng phía sau nó. Mã OTP được hỏi khi kết nối và không bao giờ được lưu.

### VPN có cần bật trước không?

Ở chế độ Đầy đủ thì không: VPN tự kết nối khi có ứng dụng cần tới mạng của nó, mất vài giây ở lần đầu. Muốn sẵn sàng từ đầu, bật Cài đặt › Mạng › **Kết nối VPN khi mở protunel**. Ở chế độ Đơn giản, mỗi VPN có công tắc riêng và tự kết nối lại khi mở protunel.

### Sai mật khẩu VPN thì chuyện gì xảy ra?

VPN thử một lần rồi dừng, để không làm khóa tài khoản của bạn. Mở **Cài đặt…** của VPN và sửa mật khẩu; lần cần tiếp theo VPN tự kết nối. Hoặc bấm **Kết nối lại ngay**.

### Tôi đổi Wi-Fi và VPN bị treo?

VPN nhận ra việc đổi mạng chậm hơn tunnel SSH. Bấm **Kết nối lại ngay** để không phải chờ.

### Máy chủ SSH của tôi nằm sau VPN?

Khai báo địa chỉ máy chủ đó, hoặc dải chứa nó, trong các mạng của VPN. Tunnel tự đi qua VPN và tự kết nối VPN khi cần.

### "Chứng chỉ máy chủ đã thay đổi" nghĩa là gì?

Gateway đưa ra chứng chỉ khác lần trước. Hãy hỏi quản trị viên trước khi bấm **Quên vân tay đã lưu**: đây có thể là gia hạn chứng chỉ, cũng có thể là có người chặn kết nối.

## Tunnel SSH

### Đăng nhập bằng cách nào?

Mật khẩu, tệp khóa riêng, hoặc SSH agent (Pageant trên Windows, `$SSH_AUTH_SOCK` trên Linux).

### Kết nối qua máy trung gian (bastion, jump host)?

Tạo tunnel cho máy trung gian trước. Ở tunnel còn lại, chọn máy đó trong ô **Kết nối qua**. Khi bạn kết nối tunnel trong, protunel tự kết nối cả chuỗi.

### Port forward dùng khi nào?

Khi bạn cần một cổng cố định trên máy mình dẫn tới một dịch vụ, ví dụ `127.0.0.1:5433` tới `10.20.5.7:5432`. Chuột phải vào tunnel › **Hiện port forward**. Thêm hoặc xóa được ngay cả khi tunnel đang chạy.

Chỉ có forward từ máy bạn tới máy chủ (`ssh -L`). Không có remote forward (`ssh -R`).

### Tunnel bị rớt thì sao?

protunel tự kết nối lại với khoảng chờ tăng dần, tối đa 30 giây mỗi lần, và giữ nguyên các cổng cục bộ. Khi chuyển sang mạng khác, tunnel trở lại sau khoảng 10 giây. Sai mật khẩu hoặc sai khóa thì không thử lại.

Chỉnh số lần thử ở Cài đặt › Tunnel.

### Thêm nhiều máy chủ cùng lúc?

Ghi một dải vào ô Máy chủ, ví dụ `10.1.1.1-10` (tối đa 256 địa chỉ), hoặc [nhập từ WinSCP](#nhập-từ-winscp-thế-nào).

### Sao không thấy cổng SOCKS5 riêng cho từng tunnel nữa?

Một địa chỉ chung, `127.0.0.1:1090`, đã thay thế: nó tự chọn kết nối theo mạng. Tunnel cũ đang có cổng riêng vẫn giữ cho tới khi bạn tắt.

## Chế độ Đơn giản

### Bắt đầu thế nào?

1. Bấm **Mở tệp…**, hoặc kéo tệp của quản trị viên vào cửa sổ.
2. Nhập mật khẩu mở tệp, nếu được hỏi.
3. Bấm **Thiết lập và bật**, rồi mở trang nội bộ bằng trình duyệt.

### Có trang không mở được?

Bấm **Có trang không mở được?**, dán địa chỉ rồi bấm **Kiểm tra**. protunel cho biết vấn đề nằm ở đâu: VPN chưa bật, máy chủ chưa kết nối, chính trang đó không trả lời, hay địa chỉ chưa có trong danh sách.

### Báo lỗi cho quản trị viên thế nào?

Bấm **Sao chép chi tiết cho quản trị viên** rồi dán vào tin nhắn. Nội dung không chứa mật khẩu.

### Quản trị viên gửi tệp mới thì sao?

Kéo tệp vào cửa sổ. VPN riêng, chủ đề và ngôn ngữ của bạn được giữ nguyên.

### Vì sao tôi không thấy công tắc chính?

Mạng nội bộ của bạn chỉ đi qua VPN. Dùng công tắc của từng VPN.

## Dành cho quản trị viên

### Phát cấu hình cho cả nhóm thế nào?

1. Thiết lập các kết nối và mạng ở chế độ Đầy đủ, rồi thử.
2. Vào Cài đặt › Sao lưu › **Xuất**, bật **Mở ở chế độ Đơn giản**.
3. Đặt mật khẩu cho tệp nếu muốn gửi kèm mật khẩu SSH.
4. Gửi tệp, và gửi mật khẩu mở tệp qua một kênh khác.

Ai có cả tệp lẫn mật khẩu mở tệp đều dùng được các mật khẩu bên trong. Nên dùng tài khoản SSH riêng, quyền hạn thấp cho việc này.

### Có gửi kèm VPN được không?

Có, nhưng chỉ phần chung: plugin, thiết lập chung và các mạng. Tệp không bao giờ chứa profile, tên đăng nhập hay mật khẩu VPN. Mỗi người tự thêm phần của mình.

### Tunnel dùng tệp khóa riêng thì sao?

Tệp xuất chỉ chứa đường dẫn tới khóa, không chứa khóa. Dùng mật khẩu cho cấu hình phát chung, hoặc gửi khóa riêng.

### Chế độ Đơn giản có phải là khóa quyền không?

Không. Người dùng có thể chuyển sang chế độ Đầy đủ bất cứ lúc nào. Hãy giới hạn quyền ở phía máy chủ.

### Cài sẵn cho nhiều máy Windows?

Dùng bản `.msi`: bản này cài luôn dịch vụ mạng cho mọi người dùng trên máy.

## Terminal

### Mở terminal thế nào?

Bấm **Terminal** ở cửa sổ chính, hoặc Ctrl+T. Mỗi tunnel là một máy chủ trong danh sách. Nếu máy chủ chỉ dùng cho terminal, để trống phần mạng.

### Sao chép và dán?

Bôi đen là sao chép. Dán bằng chuột phải hoặc Ctrl+Shift+V. Ctrl+C luôn là lệnh ngắt.

### Gõ một lệnh vào nhiều máy chủ?

1. Trong danh sách máy chủ, Ctrl+click để chọn nhiều máy rồi bấm **Mở trong 1 tab**.
2. Bật **Gõ đồng thời** (Ctrl+Shift+B).

Có thể loại từng khung ra. Khi phóng to một khung, gõ đồng thời tạm dừng.

### Lưu bộ cửa sổ hay dùng?

Lưu các tab thành **workspace**. Sau khi đóng cửa sổ, bạn cũng có thể chọn **Khôi phục phiên trước**. protunel mở lại các shell mới; chương trình đang chạy dở không được giữ lại, trừ khi bạn dùng `tmux` hoặc `screen` trên máy chủ.

### Bôi đen không được trong tmux, vim?

Cài đặt › Terminal › **Cho chương trình trên máy chủ dùng chuột trong terminal** đang bật. Tắt đi, hoặc giữ Shift khi kéo.

### Gợi ý lệnh lấy từ đâu? Có gửi đi đâu không?

Từ các lệnh bạn đã chạy trên từng máy chủ, chỉ lưu trên máy này và không có trong tệp xuất. protunel bỏ qua các dòng trông như có mật khẩu và các dòng bắt đầu bằng dấu cách. Xóa hoặc tắt ở Cài đặt › Terminal.

### Terminal bị rớt?

Bấm Enter trong khung để kết nối lại.

## Tệp trên máy chủ

### Mở ở đâu?

Trong một khung terminal, bấm biểu tượng thư mục hoặc Ctrl+Shift+O.

### Tải lên, tải xuống?

- Tải lên: kéo tệp từ máy vào bảng tệp.
- Tải xuống: chọn tệp rồi bấm tải xuống. Tệp vào thư mục Downloads và không ghi đè tệp có sẵn.
- Trên Windows, kéo thẳng tệp từ bảng ra Explorer hoặc Desktop.

Đóng bảng thì việc truyền vẫn tiếp tục.

### Sao chép giữa hai máy chủ?

Kéo tệp từ bảng này sang bảng kia. Nếu máy A đăng nhập được máy B bằng khóa, dữ liệu đi thẳng; nếu không thì đi qua máy bạn.

### Sửa tệp có an toàn không?

Nếu ai đó đã sửa tệp từ lúc bạn mở, protunel hỏi trước khi ghi đè. Tệp văn bản sửa được tới 2 MB.

### Xóa nhầm có lấy lại được không?

Không. Máy chủ không có thùng rác, và protunel hỏi xác nhận trước khi xóa.

### Vì sao báo không có quyền?

Bảng tệp dùng đúng quyền của tài khoản SSH và không có `sudo`.

## Mật khẩu và bảo mật

### Mật khẩu được lưu ở đâu?

- **Tunnel**: trong Windows Credential Manager, hoặc Secret Service trên Linux (GNOME Keyring, KWallet, KeePassXC).
- **VPN**: mã hóa trong dữ liệu của protunel, bằng một khóa nằm trong kho nói trên.

### "Khóa máy chủ chưa xác định" là gì?

Đây là lần đầu bạn kết nối tới máy chủ đó. Hãy đối chiếu fingerprint với quản trị viên rồi mới bấm **Tin tưởng & Kết nối**.

### "Khóa máy chủ đã thay đổi" thì làm gì?

protunel đã từ chối kết nối. Điều này bình thường nếu máy chủ vừa được cài lại, nhưng cũng có thể là có người chặn kết nối. Hãy hỏi quản trị viên trước khi bấm **Bỏ tin cậy khóa cũ và kết nối lại**.

### Người khác trong mạng có dùng được proxy của tôi không?

Không. Mọi cổng của protunel chỉ nghe trên `127.0.0.1`. Tuy vậy, các chương trình và người dùng khác trên cùng máy vẫn dùng được các cổng đó.

### Phần mềm độc hại trên máy tôi lợi dụng được công tắc không?

Một phần. Chương trình chạy dưới tài khoản của bạn có thể chuyển hướng các dải IP nội bộ và những mục đã được duyệt. Nó không tự thêm được tên miền hay dải IP công cộng mới, và không chiếm được DNS hoặc gateway của máy. Trên Linux, bạn có thể đặt để hệ thống hỏi mật khẩu mỗi lần bật: xem [README](../README.md#on-linux).

## Sao lưu và chuyển máy

### Chuyển sang máy mới thế nào?

1. Ở máy cũ: Cài đặt › Sao lưu › **Xuất**, và đặt mật khẩu cho tệp để mang theo mật khẩu SSH.
2. Ở máy mới: Cài đặt › Sao lưu › **Nhập**.
3. Chép các tệp khóa riêng sang, nếu có.
4. Nhập lại profile hoặc mật khẩu của từng VPN.

Quên mật khẩu của tệp thì không khôi phục được các mật khẩu bên trong.

### Nhập có xóa cấu hình đang có không?

Bạn thấy bản xem trước và chọn từng phần. Tunnel được thêm hoặc cập nhật, máy chủ đã tin cậy được gộp. Phần **Mạng** thì **thay thế** toàn bộ các mạng hiện có.

### Nhập từ WinSCP thế nào?

1. Trong WinSCP: Tools › Export/Backup configuration.
2. Trong protunel: Cài đặt › Sao lưu › **Nhập từ WinSCP…**.
3. Xóa tệp `WinSCP.ini` vừa xuất: ai có tệp đều đọc được mọi mật khẩu đã lưu.

Nếu WinSCP có master password, hãy tắt nó trước khi xuất.

### Xuất có gồm gợi ý lệnh và workspace không?

Không. Chúng chỉ nằm trên máy này.

## Cập nhật và gỡ cài đặt

### Cập nhật thế nào?

| Bản cài | Cách cập nhật |
| --- | --- |
| Windows, AppImage | Trong ứng dụng: bấm **Khởi động lại để cập nhật** khi có bản mới |
| Arch | `sudo pacman -Syu` |
| `.deb`, `.rpm` | Tải gói mới từ trang Releases |

Tunnel đang chạy tự kết nối lại sau khi cập nhật từ trong ứng dụng.

### Đóng cửa sổ thì protunel có dừng không?

Mặc định là không: protunel ẩn xuống khay hệ thống và tunnel vẫn chạy. Muốn thoát, dùng **Thoát** trong menu ở khay, hoặc tắt Cài đặt › Chung › **Đóng xuống khay hệ thống**. Nếu trình sửa tệp còn nội dung chưa lưu, protunel hỏi về nội dung đó trước; trả lời xong thì thoát lại lần nữa.

### Gỡ sạch thế nào?

1. Cài đặt › Sao lưu › **Xóa toàn bộ dữ liệu**. Thao tác này xóa mọi kết nối, mật khẩu và cài đặt, và không thể hoàn tác.
2. Gỡ protunel như một ứng dụng bình thường. Trên Windows, chọn **Yes** khi được hỏi quyền quản trị để gỡ luôn dịch vụ mạng.

Với bản `.exe`, trình gỡ cũng có ô đánh dấu để xóa dữ liệu và mật khẩu.

### Dữ liệu và log nằm ở đâu?

| | Windows | Linux |
| --- | --- | --- |
| Dữ liệu | `%APPDATA%\com.admin.protunel` | `~/.local/share/com.admin.protunel` |
| Log | `%LOCALAPPDATA%\com.admin.protunel\logs\protunel.log` | `~/.local/share/com.admin.protunel/logs/protunel.log` |

Log không chứa mật khẩu, nhưng có tên và địa chỉ các máy chủ bạn kết nối tới. Hãy xem lại trước khi gửi cho người khác.

## Linux

### Vì sao bản AppImage không có công tắc?

Công tắc cần một chương trình trợ giúp được cài bằng quyền quản trị, và AppImage không cài gì vào máy. Dùng gói `.deb`, `.rpm` hoặc Arch, hoặc đặt proxy theo hướng dẫn ở Cài đặt › Mạng.

### Không lưu được mật khẩu?

Chưa có Secret Service nào chạy. Cài `gnome-keyring`, hoặc bật Secret Service trong KeePassXC.

### Bật công tắc nhưng báo không được cấp quyền?

Máy chưa có chương trình hỏi mật khẩu. Chạy một polkit agent, như `hyprpolkitagent` hoặc `polkit-gnome`, rồi thử lại.

### Không thấy biểu tượng ở khay?

GNOME cần tiện ích AppIndicator. Không có khay thì đóng cửa sổ là thoát protunel.

### Cửa sổ bị chậm trên Wayland, hoặc không tự chạy trên Hyprland?

Xem [Linux notes](../README.md#linux-notes) trong README.

## Xử lý lỗi

### Không vào được một địa chỉ, kiểm tra theo thứ tự nào?

1. Mở Cài đặt › Mạng › **Kết nối gần đây** và thử lại địa chỉ đó.
2. **Không thấy địa chỉ trong danh sách**: ứng dụng không đi qua protunel. Kiểm tra công tắc, và kiểm tra mạng đó có đang chờ duyệt hoặc bị bỏ qua không.
3. **Ghi "Đi thẳng"**: địa chỉ chưa thuộc kết nối nào. Thêm nó vào các mạng của kết nối đúng.
4. **Ghi đúng kết nối nhưng có lỗi màu đỏ**: xem bảng bên dưới.
5. **Ghi đúng kết nối và không có lỗi**: protunel đã tới nơi. Kiểm tra chính dịch vụ đó.

### Các lỗi hay gặp

| Thông báo | Nghĩa là | Cách xử lý |
| --- | --- | --- |
| `authentication failed` | Máy chủ SSH từ chối đăng nhập | Kiểm tra tên đăng nhập, mật khẩu hoặc khóa |
| `connect failed: …` | Không tới được máy chủ | Kiểm tra địa chỉ, cổng, Internet, hoặc VPN mà máy chủ cần |
| `the VPN stopped: …` | VPN đã dừng vì một lỗi cần bạn xử lý | Sửa theo lý do ghi phía sau, rồi kết nối lại VPN |
| `cannot resolve … through VPN …` | DNS của VPN không biết tên này | Kiểm tra tên và ô máy chủ DNS của VPN |
| `Address already in use` | Ứng dụng khác đang dùng cổng của protunel | Đóng ứng dụng đó rồi bấm **Thử lại**, hoặc bấm **Đổi cổng** |
| "Dịch vụ mạng không khớp với phiên bản protunel này" | Dịch vụ là bản cũ | Bấm **Cài dịch vụ** |
| "Một phiên protunel khác trên máy này đang dùng dịch vụ mạng" | Một người dùng Windows khác đang bật công tắc | Tắt công tắc ở phiên đó |

### Trình duyệt mất mạng sau khi protunel bị tắt đột ngột (Windows)?

Mở lại protunel: nó tự khôi phục proxy của Windows. Nếu vẫn chưa được, vào Settings › Network & internet › Proxy và tắt "Use setup script".

### Trên Linux, bật lại protunel nhưng Firefox vẫn chưa vào được trang nội bộ?

Điều này chỉ xảy ra khi bạn đặt PAC bằng tay: Firefox tạm bỏ qua một proxy vừa lỗi tới 30 phút. Khởi động lại Firefox, hoặc đặt `network.proxy.failover_timeout` thành `10` trong `about:config`.

### Báo lỗi ở đâu?

Cài đặt › Giới thiệu › **Báo lỗi**. Trang đó công khai: hãy xóa tên máy chủ, địa chỉ và mật khẩu khỏi những gì bạn gửi.
