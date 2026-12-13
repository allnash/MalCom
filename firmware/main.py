# Starts the MalCom shape link on power-up. Role comes from the "role" file
# on the dongle ("tx" or "rx"); see tools/deploy.sh.
# Ctrl-C on the USB serial port stops it and gives the MicroPython prompt back.
import malcom
malcom.run()
