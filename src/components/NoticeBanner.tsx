import React from 'react';

interface NoticeBannerProps {
  notice: string;
  exiting: boolean;
}

export const NoticeBanner: React.FC<NoticeBannerProps> = ({ notice, exiting }) => {
  if (!notice && !exiting) return null;
  return (
    <>
      <div className={`notice-banner ${exiting ? 'is-exiting' : ''}`} role="status">
        <span className="notice-banner-dot" aria-hidden="true" />
        <span className="notice-banner-text">
          {exiting ? '正在保存布局并完成文件操作…' : notice}
        </span>
      </div>
      {exiting && <div className="exiting-veil" />}
    </>
  );
};
