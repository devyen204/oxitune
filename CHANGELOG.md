# Changelog

## Unreleased

### Cài đặt và cập nhật

- Bộ cài Windows x64 hỗ trợ cài cho người dùng hiện tại, tạo lối tắt và gỡ cài đặt trong Settings → Apps. Không cần quyền quản trị.
- App kiểm tra phiên bản tối thiểu khi khởi động và mỗi 24 giờ. Nếu phiên bản đang dùng quá cũ, app dừng phát và cho phép cập nhật, thử lại, tải thủ công hoặc thoát. Tắt thông báo tùy chọn vẫn giữ kiểm tra bắt buộc.
- App nhớ ngưỡng đã nhận khi mất mạng. Nếu chưa nhận được ngưỡng nào, app vẫn mở được khi ngoại tuyến. Quá trình tải bản cập nhật có giới hạn thời gian chờ để người dùng có thể thử lại khi kết nối bị treo.
- Người dùng v0.1.0 cần nâng cấp lần đầu qua nút cập nhật cũ hoặc tải thủ công. Bản v0.1.0 chưa hỗ trợ yêu cầu cập nhật bắt buộc.

### Nghe nhạc và video

- Giới hạn video ở 24 fps, giữ tốc độ gốc với nguồn có tốc độ khung hình thấp hơn. Âm thanh vẫn phát độc lập. Thêm tùy chọn giải mã video bằng phần cứng trong Cài đặt, mặc định dùng CPU.
- Chuyển xử lý ảnh sang luồng giải mã, tái sử dụng bộ nhớ và bỏ khung hình cũ khi giao diện bận. Nếu video bị đen khi bật tăng tốc, hãy tắt tùy chọn này.
- Giới hạn số tác vụ tải trước và tìm luồng phát khi chuyển bài nhanh. Ưu tiên lựa chọn mới nhất trong các yêu cầu đang chờ.
- Sửa lỗi tắt trộn bài làm nhảy sang bản trùng tên có cùng ID, hoặc đặt bài vừa thêm vào vị trí của bài đã xóa.
- Sửa thanh tiến trình hiển thị thời gian của bài trước khi bài mới đang tải. Giữ vị trí tua mà người dùng đã chọn trong lúc chờ.

### Giao diện và dữ liệu

- Điều chỉnh khung phát và thanh âm lượng để nút tải vẫn hiển thị ở cửa sổ 720×480.
- Giảm sao chép hàng đợi khi thay đổi cài đặt liên tục và thử lưu lại nếu ghi tệp thất bại.
- Sửa tràn ngang trên trang tải bản cài, cách hiển thị lệnh cài FFmpeg và biểu đồ bộ nhớ. Dừng vẽ EQ khi cuộn khỏi khu vực xem thử.

## 0.1.0

First release of Oxitune.

- YouTube Music search, radios and home shelves through Innertube, audio and
  optional video through yt-dlp and ffmpeg
- Personal home shelves and taste-ordered radios from a local history
- Playlists, synced lyrics, SponsorBlock, 10-band EQ, speed, sleep timer
- Single instance; on Windows a tray icon with background playback
- Updates itself from GitHub releases, on request
- Keeps its own `yt-dlp` up to date and says how to install what is missing
- Remembers the window size and position; no console window on Windows
- English and Vietnamese interface
