#include "json.hpp"
#include "platform.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <sstream>

namespace protunel::json {

void Value::zeroize() noexcept
{
    if (auto *s = std::get_if<std::string>(&data))
    {
        secure_zero_string(*s);
    }
    else if (auto *a = std::get_if<Array>(&data))
    {
        for (auto &el : *a)
            el.zeroize();
        a->clear();
    }
    else if (auto *o = std::get_if<Object>(&data))
    {
        for (auto &[k, v] : *o)
            v.zeroize();
        o->clear();
    }
}

bool is_valid_utf8(std::string_view s) noexcept
{
    size_t i = 0;
    const size_t n = s.size();
    while (i < n)
    {
        unsigned char c = static_cast<unsigned char>(s[i]);
        if (c <= 0x7F)
        {
            ++i;
        }
        else if (c >= 0xC2 && c <= 0xDF)
        {
            if (i + 1 >= n)
                return false;
            unsigned char c1 = static_cast<unsigned char>(s[i + 1]);
            if ((c1 & 0xC0) != 0x80)
                return false;
            i += 2;
        }
        else if (c >= 0xE0 && c <= 0xEF)
        {
            if (i + 2 >= n)
                return false;
            unsigned char c1 = static_cast<unsigned char>(s[i + 1]);
            unsigned char c2 = static_cast<unsigned char>(s[i + 2]);
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80)
                return false;
            if (c == 0xE0 && c1 < 0xA0)
                return false; // overlong
            if (c == 0xED && c1 >= 0xA0)
                return false; // UTF-16 surrogate
            i += 3;
        }
        else if (c >= 0xF0 && c <= 0xF4)
        {
            if (i + 3 >= n)
                return false;
            unsigned char c1 = static_cast<unsigned char>(s[i + 1]);
            unsigned char c2 = static_cast<unsigned char>(s[i + 2]);
            unsigned char c3 = static_cast<unsigned char>(s[i + 3]);
            if ((c1 & 0xC0) != 0x80 || (c2 & 0xC0) != 0x80 || (c3 & 0xC0) != 0x80)
                return false;
            if (c == 0xF0 && c1 < 0x90)
                return false; // overlong
            if (c == 0xF4 && c1 >= 0x90)
                return false; // > U+10FFFF
            i += 4;
        }
        else
        {
            return false;
        }
    }
    return true;
}

namespace {

constexpr int kMaxDepth = 64;

void append_utf8(std::string &out, uint32_t cp)
{
    if (cp <= 0x7F)
    {
        out.push_back(static_cast<char>(cp));
    }
    else if (cp <= 0x7FF)
    {
        out.push_back(static_cast<char>(0xC0 | ((cp >> 6) & 0x1F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
    else if (cp <= 0xFFFF)
    {
        out.push_back(static_cast<char>(0xE0 | ((cp >> 12) & 0x0F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
    else
    {
        out.push_back(static_cast<char>(0xF0 | ((cp >> 18) & 0x07)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
}

class Parser
{
  public:
    Parser(std::string_view s, std::string &err) : s_(s), err_(err) {}

    std::optional<Value> parse_root()
    {
        skip_ws();
        auto v = parse_value(0);
        if (!v)
            return std::nullopt;
        skip_ws();
        if (pos_ != s_.size())
        {
            err_ = "trailing characters after JSON value";
            return std::nullopt;
        }
        return v;
    }

  private:
    void skip_ws()
    {
        while (pos_ < s_.size())
        {
            char c = s_[pos_];
            if (c == ' ' || c == '\t' || c == '\r' || c == '\n')
                ++pos_;
            else
                break;
        }
    }

    std::optional<Value> parse_value(int depth)
    {
        if (depth > kMaxDepth)
        {
            err_ = "JSON nesting depth exceeded";
            return std::nullopt;
        }
        skip_ws();
        if (pos_ >= s_.size())
        {
            err_ = "unexpected end of JSON";
            return std::nullopt;
        }
        char c = s_[pos_];
        switch (c)
        {
        case '{':
            return parse_object(depth + 1);
        case '[':
            return parse_array(depth + 1);
        case '"':
        {
            auto str = parse_string();
            if (!str)
                return std::nullopt;
            return Value(std::move(*str));
        }
        case 't':
            if (s_.substr(pos_, 4) == "true")
            {
                pos_ += 4;
                return Value(true);
            }
            err_ = "invalid literal";
            return std::nullopt;
        case 'f':
            if (s_.substr(pos_, 5) == "false")
            {
                pos_ += 5;
                return Value(false);
            }
            err_ = "invalid literal";
            return std::nullopt;
        case 'n':
            if (s_.substr(pos_, 4) == "null")
            {
                pos_ += 4;
                return Value(nullptr);
            }
            err_ = "invalid literal";
            return std::nullopt;
        default:
            if (c == '-' || (c >= '0' && c <= '9'))
                return parse_number();
            err_ = "unexpected character in JSON";
            return std::nullopt;
        }
    }

    std::optional<uint16_t> parse_hex4()
    {
        if (pos_ + 4 > s_.size())
        {
            err_ = "truncated \\u escape";
            return std::nullopt;
        }
        uint16_t val = 0;
        for (int i = 0; i < 4; ++i)
        {
            char c = s_[pos_++];
            val <<= 4;
            if (c >= '0' && c <= '9')
                val |= static_cast<uint16_t>(c - '0');
            else if (c >= 'a' && c <= 'f')
                val |= static_cast<uint16_t>(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F')
                val |= static_cast<uint16_t>(c - 'A' + 10);
            else
            {
                err_ = "invalid hex digit in \\u escape";
                return std::nullopt;
            }
        }
        return val;
    }

    std::optional<std::string> parse_string()
    {
        if (pos_ >= s_.size() || s_[pos_] != '"')
        {
            err_ = "expected '\"'";
            return std::nullopt;
        }
        ++pos_;
        std::string out;
        while (pos_ < s_.size())
        {
            unsigned char c = static_cast<unsigned char>(s_[pos_++]);
            if (c == '"')
                return out;
            if (c < 0x20)
            {
                err_ = "unescaped control character in string";
                return std::nullopt;
            }
            if (c != '\\')
            {
                out.push_back(static_cast<char>(c));
                continue;
            }
            if (pos_ >= s_.size())
            {
                err_ = "unterminated escape sequence";
                return std::nullopt;
            }
            char esc = s_[pos_++];
            switch (esc)
            {
            case '"':
                out.push_back('"');
                break;
            case '\\':
                out.push_back('\\');
                break;
            case '/':
                out.push_back('/');
                break;
            case 'b':
                out.push_back('\b');
                break;
            case 'f':
                out.push_back('\f');
                break;
            case 'n':
                out.push_back('\n');
                break;
            case 'r':
                out.push_back('\r');
                break;
            case 't':
                out.push_back('\t');
                break;
            case 'u':
            {
                auto hi = parse_hex4();
                if (!hi)
                    return std::nullopt;
                uint32_t cp = *hi;
                if (cp >= 0xD800 && cp <= 0xDBFF)
                {
                    if (pos_ + 2 > s_.size() || s_[pos_] != '\\' || s_[pos_ + 1] != 'u')
                    {
                        err_ = "unpaired high surrogate";
                        return std::nullopt;
                    }
                    pos_ += 2;
                    auto lo = parse_hex4();
                    if (!lo || *lo < 0xDC00 || *lo > 0xDFFF)
                    {
                        err_ = "invalid low surrogate";
                        return std::nullopt;
                    }
                    cp = 0x10000 + (((cp - 0xD800) << 10) | (*lo - 0xDC00));
                }
                else if (cp >= 0xDC00 && cp <= 0xDFFF)
                {
                    err_ = "unexpected low surrogate";
                    return std::nullopt;
                }
                append_utf8(out, cp);
                break;
            }
            default:
                err_ = "invalid escape character";
                return std::nullopt;
            }
        }
        err_ = "unterminated string";
        return std::nullopt;
    }

    std::optional<Value> parse_number()
    {
        const size_t start = pos_;
        bool is_float = false;

        if (s_[pos_] == '-')
            ++pos_;
        if (pos_ >= s_.size())
        {
            err_ = "invalid number";
            return std::nullopt;
        }
        if (s_[pos_] == '0')
        {
            ++pos_;
        }
        else if (s_[pos_] >= '1' && s_[pos_] <= '9')
        {
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9')
                ++pos_;
        }
        else
        {
            err_ = "invalid number";
            return std::nullopt;
        }

        if (pos_ < s_.size() && s_[pos_] == '.')
        {
            is_float = true;
            ++pos_;
            if (pos_ >= s_.size() || s_[pos_] < '0' || s_[pos_] > '9')
            {
                err_ = "invalid fractional number";
                return std::nullopt;
            }
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9')
                ++pos_;
        }

        if (pos_ < s_.size() && (s_[pos_] == 'e' || s_[pos_] == 'E'))
        {
            is_float = true;
            ++pos_;
            if (pos_ < s_.size() && (s_[pos_] == '+' || s_[pos_] == '-'))
                ++pos_;
            if (pos_ >= s_.size() || s_[pos_] < '0' || s_[pos_] > '9')
            {
                err_ = "invalid exponent";
                return std::nullopt;
            }
            while (pos_ < s_.size() && s_[pos_] >= '0' && s_[pos_] <= '9')
                ++pos_;
        }

        std::string num_str(s_.substr(start, pos_ - start));
        if (!is_float)
        {
            errno = 0;
            char *endp = nullptr;
            long long v = std::strtoll(num_str.c_str(), &endp, 10);
            if (errno == 0 && endp && *endp == '\0')
                return Value(static_cast<int64_t>(v));
        }

        errno = 0;
        char *endp = nullptr;
        double d = std::strtod(num_str.c_str(), &endp);
        if (errno != 0 || !endp || *endp != '\0' || !std::isfinite(d))
        {
            err_ = "number out of range";
            return std::nullopt;
        }
        return Value(d);
    }

    std::optional<Value> parse_array(int depth)
    {
        ++pos_; // skip '['
        Array arr;
        skip_ws();
        if (pos_ < s_.size() && s_[pos_] == ']')
        {
            ++pos_;
            return Value(std::move(arr));
        }
        for (;;)
        {
            auto el = parse_value(depth);
            if (!el)
                return std::nullopt;
            arr.push_back(std::move(*el));
            skip_ws();
            if (pos_ >= s_.size())
            {
                err_ = "unterminated array";
                return std::nullopt;
            }
            if (s_[pos_] == ']')
            {
                ++pos_;
                return Value(std::move(arr));
            }
            if (s_[pos_] != ',')
            {
                err_ = "expected ',' or ']' in array";
                return std::nullopt;
            }
            ++pos_;
        }
    }

    std::optional<Value> parse_object(int depth)
    {
        ++pos_; // skip '{'
        Object obj;
        skip_ws();
        if (pos_ < s_.size() && s_[pos_] == '}')
        {
            ++pos_;
            return Value(std::move(obj));
        }
        for (;;)
        {
            skip_ws();
            auto key = parse_string();
            if (!key)
                return std::nullopt;
            skip_ws();
            if (pos_ >= s_.size() || s_[pos_] != ':')
            {
                err_ = "expected ':' after object key";
                return std::nullopt;
            }
            ++pos_;
            auto val = parse_value(depth);
            if (!val)
                return std::nullopt;
            obj[std::move(*key)] = std::move(*val);
            skip_ws();
            if (pos_ >= s_.size())
            {
                err_ = "unterminated object";
                return std::nullopt;
            }
            if (s_[pos_] == '}')
            {
                ++pos_;
                return Value(std::move(obj));
            }
            if (s_[pos_] != ',')
            {
                err_ = "expected ',' or '}' in object";
                return std::nullopt;
            }
            ++pos_;
        }
    }

    std::string_view s_;
    size_t pos_ = 0;
    std::string &err_;
};

void dump_into(const Value &v, std::string &out)
{
    if (v.is_null())
    {
        out += "null";
    }
    else if (v.is_bool())
    {
        out += v.as_bool() ? "true" : "false";
    }
    else if (v.is_int())
    {
        out += std::to_string(v.as_int());
    }
    else if (v.is_double())
    {
        double d = v.as_double();
        if (!std::isfinite(d))
        {
            out += "null";
        }
        else
        {
            char buf[64];
            std::snprintf(buf, sizeof(buf), "%.17g", d);
            out += buf;
        }
    }
    else if (v.is_string())
    {
        out.push_back('"');
        out += escape_string(v.as_string());
        out.push_back('"');
    }
    else if (v.is_array())
    {
        out.push_back('[');
        const auto &a = v.as_array();
        for (size_t i = 0; i < a.size(); ++i)
        {
            if (i > 0)
                out.push_back(',');
            dump_into(a[i], out);
        }
        out.push_back(']');
    }
    else if (v.is_object())
    {
        out.push_back('{');
        const auto &o = v.as_object();
        bool first = true;
        for (const auto &[k, val] : o)
        {
            if (!first)
                out.push_back(',');
            first = false;
            out.push_back('"');
            out += escape_string(k);
            out += "\":";
            dump_into(val, out);
        }
        out.push_back('}');
    }
}

} // namespace

std::optional<Value> parse(std::string_view input, std::string &err)
{
    if (!is_valid_utf8(input))
    {
        err = "invalid UTF-8 in JSON";
        return std::nullopt;
    }
    Parser p(input, err);
    return p.parse_root();
}

std::string escape_string(std::string_view s)
{
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s)
    {
        switch (c)
        {
        case '"':
            out += "\\\"";
            break;
        case '\\':
            out += "\\\\";
            break;
        case '\b':
            out += "\\b";
            break;
        case '\f':
            out += "\\f";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (c < 0x20)
            {
                char buf[8];
                std::snprintf(buf, sizeof(buf), "\\u%04x", c);
                out += buf;
            }
            else
            {
                out.push_back(static_cast<char>(c));
            }
            break;
        }
    }
    return out;
}

std::string dump(const Value &v)
{
    std::string out;
    out.reserve(128);
    dump_into(v, out);
    return out;
}

} // namespace protunel::json
