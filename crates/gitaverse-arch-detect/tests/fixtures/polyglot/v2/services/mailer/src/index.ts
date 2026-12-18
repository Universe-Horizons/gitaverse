import express from 'express';
import nodemailer from 'nodemailer';

const app = express();
app.use(express.json());

const transport = nodemailer.createTransport({
  host: process.env.SMTP_HOST,
  port: 587,
  auth: { user: process.env.SMTP_USER, pass: '' },
});

app.post('/send', async (req, res) => {
  await transport.sendMail({ to: req.body.to, subject: req.body.subject, text: req.body.text });
  res.status(202).end();
});

app.listen(3100);
